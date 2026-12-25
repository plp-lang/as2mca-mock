use std::cmp::Ordering;

use as2mca_api::{
  requests::{CollectionFilter, ObjectFilter, owned},
  responses::{ColumnBase, Row},
};
use chrono::{NaiveDateTime, NaiveTime};

use super::{Catalog, Dataset, Record, Value, ViewColumn};

mod aggregates;
mod predicate;

pub use aggregates::{statistics, sums};
use predicate::Predicate;

pub type QueryResult<T> = Result<T, String>;

#[derive(Clone, Copy, Default)]
pub struct Filters<'a> {
  pub object_filter: Option<ObjectFilter>,
  pub collection_filter: Option<CollectionFilter<'a>>,
  pub class_filter: Option<&'a owned::ClassFilter>,
  pub user_filter: Option<&'a owned::UserFilter>,
  pub referencing_filter: Option<&'a owned::ReferencingFilter>,
  pub additional_filter_bind: bool,
}

pub struct Query<'a> {
  dataset: Option<&'a Dataset>,
  pub rows: Vec<&'a Record>,
}

impl<'a> Query<'a> {
  pub(crate) fn new(
    catalog: &'a Catalog,
    class: Option<&str>,
    view: Option<&str>,
    archive: Option<bool>,
    filters: Filters<'_>,
  ) -> QueryResult<Self> {
    if archive == Some(true) {
      return Err("UseArchiveView is unsupported".into());
    }
    if filters.additional_filter_bind {
      return Err("AdditionalFilterBind is unsupported".into());
    }
    let dataset = class.zip(view).and_then(|(class, view)| catalog.view(class, view));
    let user = filters
      .user_filter
      .map(|filter| Predicate::user(dataset, filter))
      .transpose()?;
    let referencing = filters
      .referencing_filter
      .map(|filter| ReferenceMatch::new(dataset, filter))
      .transpose()?;
    let rows = dataset
      .into_iter()
      .flat_map(Dataset::rows)
      .filter(|record| {
        filters.object_filter.is_none_or(|filter| filter.object_id == record.id)
          && filters
            .collection_filter
            .is_none_or(|filter| Some(filter.collection_id) == record.collection_id)
          && filters
            .class_filter
            .is_none_or(|filter| filter.class_info.iter().any(|class| class.class_id == record.class_id))
          && referencing.as_ref().is_none_or(|filter| filter.matches(record))
          && user.as_ref().is_none_or(|filter| filter.matches(record))
      })
      .collect();
    Ok(Self { dataset, rows })
  }

  pub(crate) fn count(&self) -> QueryResult<Option<i64>> {
    if self.dataset.is_none() {
      return Ok(None);
    }
    i64::try_from(self.rows.len())
      .map(Some)
      .map_err(|_| "row count is too large".into())
  }

  pub(crate) fn render(mut self, order: Option<&str>, limit: Option<i64>, hint: Option<&str>) -> QueryResult<Vec<Row>> {
    // Optimizer hints have no effect on an in-memory scan.
    if let Some(hint) = hint
      && !matches!(hint, "" | "FIRST_ROWS" | "ALL_ROWS" | "RULE" | "CHOOSE")
    {
      return Err(format!("unsupported Hint: {hint}"));
    }
    let order = order
      .map(|order| order_terms(order, |name| Field::resolve(self.dataset, name)))
      .transpose()?
      .unwrap_or_default();
    sort_by(&mut self.rows, &order, |record, field| field.cell(record));
    let limit = limit
      .map(usize::try_from)
      .transpose()
      .map_err(|_| "RowsLimit must be nonnegative")?;
    if let Some(limit) = limit {
      self.rows.truncate(limit);
    }
    Ok(
      self
        .dataset
        .into_iter()
        .flat_map(|dataset| self.rows.iter().map(|record| dataset.row_output(record)))
        .collect(),
    )
  }
}

struct ReferenceMatch<'a> {
  id: i64,
  fields: Vec<Field<'a>>,
}

impl<'a> ReferenceMatch<'a> {
  fn new(dataset: Option<&'a Dataset>, request: &owned::ReferencingFilter) -> QueryResult<Self> {
    let id = request
      .referencing_object_id
      .ok_or("ReferencingFilter requires ReferencingObjectID")?;
    let fields = if request.columns.is_empty() {
      dataset
        .into_iter()
        .flat_map(Dataset::columns)
        .filter(|column| is_object_reference(column))
        .map(|column| Field::Column(column, true))
        .collect()
    } else {
      request
        .columns
        .iter()
        .map(|request| {
          let name = request.name.as_deref().ok_or("ReferencingColumn requires Name")?;
          match Field::resolve(dataset, name)? {
            Field::Column(column, _) if is_object_reference(column) => Ok(Field::Column(column, true)),
            Field::Unavailable => Ok(Field::Unavailable),
            _ => Err(format!("not an object reference column: {name}")),
          }
        })
        .collect::<QueryResult<_>>()?
    };
    Ok(Self { id, fields })
  }

  fn matches(&self, record: &Record) -> bool {
    self
      .fields
      .iter()
      .any(|field| field.cell(record) == Some(Cell::Number(i128::from(self.id))))
  }
}

fn is_object_reference(column: &ViewColumn) -> bool {
  column.metadata.target_class_id.is_some() && column.metadata.base != ColumnBase::Collection
}

#[derive(Clone, Copy)]
enum Field<'a> {
  Id,
  ClassId,
  Column(&'a ViewColumn, bool),
  Unavailable,
}

impl<'a> Field<'a> {
  fn resolve(dataset: Option<&'a Dataset>, name: &str) -> QueryResult<Self> {
    if !identifier(name) {
      return Err(format!("invalid column name: {name}"));
    }
    match (name, dataset) {
      ("ID", _) => Ok(Self::Id),
      ("CLASS_ID", _) => Ok(Self::ClassId),
      (_, None) => Ok(Self::Unavailable),
      (_, Some(dataset)) => {
        let column = dataset.column(name).ok_or_else(|| format!("unknown column: {name}"))?;
        let reference = column.reference_name.as_deref() == Some(name);
        if reference && column.metadata.target_class_id.is_none() {
          return Err(format!("not a reference column: {name}"));
        }
        Ok(Self::Column(column, reference))
      }
    }
  }

  fn kind(self) -> Kind {
    match self {
      Self::ClassId => Kind::Text,
      Self::Unavailable => Kind::Unknown,
      Self::Column(column, true) if column.metadata.base == ColumnBase::Collection => Kind::Text,
      Self::Id | Self::Column(_, true) => Kind::Number,
      Self::Column(column, false) => match column.metadata.base {
        ColumnBase::Number | ColumnBase::Collection => Kind::Number,
        ColumnBase::Date => Kind::Date,
        ColumnBase::Boolean => Kind::Boolean,
        _ => Kind::Text,
      },
    }
  }

  fn cell(self, record: &Record) -> Option<Cell> {
    match self {
      Self::Id => Some(Cell::Number(i128::from(record.id))),
      Self::ClassId => Some(Cell::Text(record.class_id)),
      Self::Unavailable => None,
      Self::Column(column, reference) => match (record.value(&column.metadata.alias)?, reference) {
        (Value::Reference { id, .. }, true) | (Value::ReferenceId(id), _) => Some(Cell::Number(i128::from(id))),
        (Value::Collection { id, .. }, true) => Some(Cell::Text(id)),
        (_, true) => None,
        (Value::Text(text) | Value::Reference { label: text, .. }, false) => Some(Cell::Text(text)),
        (Value::Number(number), false) => Some(Cell::Number(i128::from(number))),
        (Value::Collection { size, .. }, false) => Some(Cell::Number(i128::try_from(size).ok()?)),
        (Value::Date(date), false) => Some(Cell::Date(NaiveDateTime::new(date, NaiveTime::MIN))),
      },
    }
  }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
  Text,
  Number,
  Date,
  Boolean,
  Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Cell {
  Text(&'static str),
  Number(i128),
  Date(NaiveDateTime),
}

impl Cell {
  fn display(self) -> String {
    match self {
      Self::Text(text) => text.to_owned(),
      Self::Number(number) => number.to_string(),
      Self::Date(date) => date.format("%d/%m/%Y").to_string(),
    }
  }
}

fn identifier(name: &str) -> bool {
  let mut bytes = name.bytes();
  bytes
    .next()
    .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
    && bytes.all(|byte| byte.is_ascii_alphanumeric() || b"_#$".contains(&byte))
}

fn order_terms<T>(order: &str, mut resolve: impl FnMut(&str) -> QueryResult<T>) -> QueryResult<Vec<(T, bool)>> {
  order
    .split(',')
    .map(|term| {
      let mut parts = term.split_whitespace();
      let name = parts.next().ok_or("empty sort term")?;
      let descending = match parts.next().map(str::to_ascii_uppercase).as_deref() {
        None | Some("ASC") => false,
        Some("DESC") => true,
        _ => return Err(format!("unsupported sort direction: {term}")),
      };
      if parts.next().is_some() {
        return Err(format!("unsupported sort expression: {term}"));
      }
      Ok((resolve(name)?, descending))
    })
    .collect()
}

fn sort_by<T, F, V: Ord>(rows: &mut [T], order: &[(F, bool)], value: impl Fn(&T, &F) -> Option<V>) {
  if !order.is_empty() {
    rows.sort_by(|left, right| {
      order
        .iter()
        .map(|(field, descending)| match (value(left, field), value(right, field)) {
          (Some(left), Some(right)) if *descending => right.cmp(&left),
          (Some(left), Some(right)) => left.cmp(&right),
          (None, None) => Ordering::Equal,
          (None, Some(_)) => Ordering::Greater,
          (Some(_), None) => Ordering::Less,
        })
        .find(|comparison| *comparison != Ordering::Equal)
        .unwrap_or(Ordering::Equal)
    });
  }
}
