use as2mca_api::{
  requests::owned::{GroupColumns, SumColumns},
  responses::{Row, StatisticsOnColumn},
};

use crate::demo::item;

use super::{
  Cell, Field, Kind, Query, QueryResult, Record, identifier, order_terms,
  predicate::{SCALE, rounded, rounding_step},
  sort_by,
};

#[derive(Default)]
struct Numbers {
  count: i128,
  sum: i128,
  minimum: Option<i128>,
  maximum: Option<i128>,
}

impl Numbers {
  fn add(&mut self, cell: Option<Cell>) {
    if let Some(Cell::Number(number)) = cell {
      self.count += 1;
      self.sum += number;
      self.minimum = Some(self.minimum.map_or(number, |minimum| minimum.min(number)));
      self.maximum = Some(self.maximum.map_or(number, |maximum| maximum.max(number)));
    }
  }

  fn sum(&self) -> Option<i128> {
    (self.count > 0).then_some(self.sum * SCALE)
  }
}

pub fn statistics(query: Query<'_>, name: Option<&str>, precision: Option<&str>) -> QueryResult<StatisticsOnColumn> {
  let step = rounding_step(precision.or(Some("6")))?;
  let mut numbers = Numbers::default();
  if query.dataset.is_some() || name.is_some() {
    let field = numeric_field(&query, name)?;
    for row in query.rows {
      numbers.add(field.cell(row));
    }
  }
  let display = |value| decimal_string(rounded(value, step));
  Ok(StatisticsOnColumn {
    average: numbers
      .sum()
      .map(|sum| decimal_string(rounded(sum, step * numbers.count) / numbers.count)),
    minimum: numbers.minimum.map(|minimum| display(minimum * SCALE)),
    maximum: numbers.maximum.map(|maximum| display(maximum * SCALE)),
    sum: numbers.sum().map(display),
    count: query.dataset.map(|_| numbers.count.to_string()),
  })
}

pub fn sums(
  query: &Query<'_>,
  sum_columns: Option<&SumColumns>,
  group_columns: Option<&GroupColumns>,
  group_by: Option<&str>,
) -> QueryResult<Vec<Row>> {
  let groups = group_columns
    .into_iter()
    .flat_map(|group| &group.columns)
    .map(|column| {
      let name = column
        .name_in_view
        .as_deref()
        .ok_or("GroupColumn requires NameInView")?;
      let field = Field::resolve(query.dataset, name)?;
      Ok((name, output_name(name, column.name_in_select.as_deref())?, field))
    })
    .collect::<QueryResult<Vec<_>>>()?;
  let sums = sum_columns
    .into_iter()
    .flat_map(|sum| &sum.columns)
    .map(|column| {
      let name = column.name_in_view.as_deref().ok_or("SumColumn requires NameInView")?;
      Ok((
        name,
        output_name(name, column.name_in_select.as_deref())?,
        numeric_field(query, Some(name))?,
        rounding_step(column.precision.as_deref())?,
      ))
    })
    .collect::<QueryResult<Vec<_>>>()?;
  let columns: Vec<_> = groups
    .iter()
    .map(|&(source, name, _)| (source, name))
    .chain(sums.iter().map(|&(source, name, _, _)| (source, name)))
    .collect();
  for (index, &(_, name)) in columns.iter().enumerate() {
    if columns[..index].iter().any(|&(_, other)| name == other) {
      return Err(format!("duplicate aggregate column: {name}"));
    }
  }
  let order = group_by
    .map(|order| {
      order_terms(order, |name| {
        columns
          .iter()
          .position(|&(_, alias)| alias == name)
          .or_else(|| columns.iter().position(|&(source, _)| source == name))
          .ok_or_else(|| format!("unknown GroupBy column: {name}"))
      })
    })
    .transpose()?
    .unwrap_or_default();
  if query.dataset.is_none() {
    return Ok(Vec::new());
  }
  if sums.is_empty() {
    return Err("SumColumns must specify a numeric column".into());
  }

  let group_fields: Vec<_> = groups.iter().map(|&(_, _, field)| field).collect();
  let sum_fields: Vec<_> = sums.iter().map(|&(_, _, field, _)| field).collect();
  let mut values: Vec<Vec<Option<Cell>>> = group_rows(&query.rows, &group_fields, &sum_fields)
    .into_iter()
    .map(|(key, totals)| {
      key
        .into_iter()
        .chain(
          totals
            .iter()
            .zip(&sums)
            .map(|(total, &(_, _, _, step))| total.sum().map(|value| Cell::Number(rounded(value, step)))),
        )
        .collect()
    })
    .collect();
  sort_by(&mut values, &order, |row, index| row[*index]);
  Ok(
    values
      .into_iter()
      .map(|row| Row {
        row_item: row
          .into_iter()
          .zip(&columns)
          .enumerate()
          .filter_map(|(index, (value, &(_, name)))| {
            let output = match value? {
              Cell::Number(number) if index >= groups.len() => decimal_string(number),
              value => value.display(),
            };
            Some(item(name, output))
          })
          .collect(),
      })
      .collect(),
  )
}

fn group_rows(rows: &[&Record], groups: &[Field<'_>], sums: &[Field<'_>]) -> Vec<(Vec<Option<Cell>>, Vec<Numbers>)> {
  let mut buckets = Vec::new();
  if groups.is_empty() {
    buckets.push((Vec::new(), sums.iter().map(|_| Numbers::default()).collect::<Vec<_>>()));
  }
  for row in rows {
    let key = groups.iter().map(|field| field.cell(row)).collect::<Vec<_>>();
    let index = buckets
      .iter()
      .position(|(existing, _)| *existing == key)
      .unwrap_or_else(|| {
        buckets.push((key, sums.iter().map(|_| Numbers::default()).collect()));
        buckets.len() - 1
      });
    for (total, field) in buckets[index].1.iter_mut().zip(sums) {
      total.add(field.cell(row));
    }
  }
  buckets
}

fn numeric_field<'a>(query: &Query<'a>, name: Option<&str>) -> QueryResult<Field<'a>> {
  let name = name.ok_or("numeric column name is required")?;
  let field = Field::resolve(query.dataset, name)?;
  if !matches!(field.kind(), Kind::Number | Kind::Unknown) {
    return Err(format!("expected a numeric column: {name}"));
  }
  Ok(field)
}

fn output_name<'a>(source: &'a str, alias: Option<&'a str>) -> QueryResult<&'a str> {
  let name = alias.unwrap_or(source);
  if !identifier(name) {
    return Err(format!("invalid aggregate output name: {name}"));
  }
  Ok(name)
}

fn decimal_string(value: i128) -> String {
  let sign = if value < 0 { "-" } else { "" };
  let whole = (value / SCALE).abs();
  let fraction = (value % SCALE).abs();
  if fraction == 0 {
    return format!("{sign}{whole}");
  }
  let fraction = format!("{fraction:018}");
  format!("{sign}{whole}.{}", fraction.trim_end_matches('0'))
}
