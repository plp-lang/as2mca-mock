//! Immutable synthetic catalog shared by mock metadata and row queries.

use std::sync::LazyLock;

use as2mca_api::responses::{BackwardReference, Class, Column, Invisible, Row, RowItem, View};
use chrono::NaiveDate;
use quick_xml::DeError;

mod fixtures;
pub(crate) mod query;
pub(crate) use fixtures::GUIDE_GROUP;

static CATALOG: LazyLock<Result<Catalog, DeError>> = LazyLock::new(fixtures::build);

/// Returns the embedded catalog; no file or network access is needed.
///
/// # Errors
///
/// Returns an error if the embedded column schema cannot be decoded.
pub fn catalog() -> Result<&'static Catalog, DeError> {
  CATALOG.as_ref().map_err(|error| DeError::Custom(error.to_string()))
}

pub struct Catalog {
  datasets: [Dataset; 4],
}

impl Catalog {
  #[must_use]
  pub const fn datasets(&self) -> &[Dataset] {
    &self.datasets
  }

  #[must_use]
  pub fn dataset(&self, class_id: &str) -> Option<&Dataset> {
    self.datasets.iter().find(|dataset| dataset.class.id == class_id)
  }

  #[must_use]
  pub fn view(&self, class_id: &str, short_name: &str) -> Option<&Dataset> {
    self
      .dataset(class_id)
      .filter(|dataset| dataset.view.short_name == short_name)
  }

  #[must_use]
  pub fn view_by_id(&self, view_id: i64) -> Option<&Dataset> {
    self.datasets.iter().find(|dataset| dataset.view.id == view_id)
  }

  pub(crate) fn backward_references(
    &self,
    class_id: &str,
    object_id: i64,
    source_class: Option<&str>,
  ) -> Vec<BackwardReference> {
    if !self
      .dataset(class_id)
      .is_some_and(|dataset| dataset.rows.iter().any(|row| row.id == object_id))
    {
      return Vec::new();
    }

    self
      .datasets
      .iter()
      .filter(|dataset| source_class.is_none_or(|class| dataset.class.id == class))
      .flat_map(|dataset| {
        dataset.columns.iter().filter_map(move |column| {
          let metadata = &column.metadata;
          if metadata.target_class_id.as_deref() != Some(class_id)
            || !dataset
              .rows
              .iter()
              .any(|row| row.value(&metadata.alias).and_then(Value::reference_id) == Some(object_id))
          {
            return None;
          }
          // The column qualifier ends in the displayed field; the reference points to its owner.
          let qual = metadata
            .qual
            .rsplit_once('.')
            .map_or(metadata.qual.as_str(), |(path, _)| path);
          Some(BackwardReference {
            class_id: Some(dataset.class.id.clone()),
            class_name: Some(dataset.class.name.clone()),
            qual: Some(qual.to_owned()),
            qual_name: Some(metadata.name.clone()),
          })
        })
      })
      .collect()
  }
}

/// A class, its default view, and the records available in that view.
pub struct Dataset {
  pub class: Class,
  pub view: View,
  columns: Vec<ViewColumn>,
  rows: Vec<Record>,
}

impl Dataset {
  fn new(class: Class, view: View, mut columns: Vec<Column>, rows: Vec<Record>) -> Self {
    columns.sort_by_key(|column| column.position);
    let mut visible = 0;
    let mut hidden = 0;
    let columns = columns
      .into_iter()
      .map(|metadata| {
        let (wire_name, reference_name) = if metadata.is_invisible == Invisible::Visible {
          visible += 1;
          (format!("C_{visible}"), Some(format!("REF{visible}")))
        } else {
          hidden += 1;
          (format!("U_{hidden}"), None)
        };
        ViewColumn {
          metadata,
          wire_name,
          reference_name,
        }
      })
      .collect();
    Self {
      class,
      view,
      columns,
      rows,
    }
  }

  #[must_use]
  pub fn columns(&self) -> &[ViewColumn] {
    &self.columns
  }

  /// Looks up a wire value name, a wire reference name, or a metadata alias.
  #[must_use]
  pub fn column(&self, name: &str) -> Option<&ViewColumn> {
    self
      .columns
      .iter()
      .find(|column| column.wire_name == name || column.reference_name.as_deref() == Some(name))
      .or_else(|| self.columns.iter().find(|column| column.metadata.alias == name))
  }

  #[must_use]
  pub fn rows(&self) -> &[Record] {
    &self.rows
  }

  /// Renders a record of this dataset for the 2MCA row protocol. Null cells are absent.
  #[must_use]
  pub fn row_output(&self, record: &Record) -> Row {
    let mut row_item = vec![
      item("ID", record.id.to_string()),
      item("CLASS_ID", record.class_id.to_owned()),
    ];
    for column in &self.columns {
      let Some(value) = record.value(&column.metadata.alias) else {
        continue;
      };
      let (display, reference) = match value {
        Value::Text(text) => (text.to_owned(), None),
        Value::Number(number) => (number.to_string(), None),
        Value::Date(date) => (date.format("%d/%m/%Y").to_string(), None),
        Value::Reference { id, label } => (label.to_owned(), Some(id.to_string())),
        Value::ReferenceId(id) => {
          let value = id.to_string();
          (value.clone(), Some(value))
        }
        Value::Collection { id, size } => (size.to_string(), Some(id.to_owned())),
      };
      row_item.push(item(&column.wire_name, display));
      if let (Some(name), Some(reference)) = (&column.reference_name, reference) {
        row_item.push(item(name, reference));
      }
    }
    Row { row_item }
  }
}

fn item(name: &str, value: String) -> RowItem {
  RowItem {
    column_name: name.to_owned(),
    value,
  }
}

pub struct ViewColumn {
  pub metadata: Column,
  pub wire_name: String,
  /// The potential REF name for this visible column; emitted only for populated references.
  pub reference_name: Option<String>,
}

pub struct Record {
  pub id: i64,
  pub class_id: &'static str,
  /// Present on a member of a collection; equal to the owning cell's collection ID.
  pub collection_id: Option<&'static str>,
  values: Vec<(&'static str, Value)>,
}

impl Record {
  /// Returns the typed value for a metadata alias. A missing entry is NULL.
  #[must_use]
  pub fn value(&self, alias: &str) -> Option<Value> {
    self
      .values
      .iter()
      .find(|(name, _)| *name == alias)
      .map(|(_, value)| *value)
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
  Text(&'static str),
  Number(i64),
  Date(NaiveDate),
  Reference {
    id: i64,
    label: &'static str,
  },
  /// An object reference whose displayed value is the numeric object ID.
  ReferenceId(i64),
  Collection {
    id: &'static str,
    size: usize,
  },
}

impl Value {
  const fn reference_id(self) -> Option<i64> {
    match self {
      Self::Reference { id, .. } | Self::ReferenceId(id) => Some(id),
      _ => None,
    }
  }
}
