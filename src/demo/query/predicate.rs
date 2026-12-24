use std::{cmp::Ordering, iter::Peekable, str::Chars};

use as2mca_api::requests::owned::{Filter, UserFilter};
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

use super::{Cell, Dataset, Field, Kind, QueryResult, Record};

pub(super) enum Predicate<'a> {
  And(Vec<Self>),
  Or(Vec<Self>),
  Test(Field<'a>, Test),
}

impl<'a> Predicate<'a> {
  pub(super) fn user(dataset: Option<&'a Dataset>, filter: &UserFilter) -> QueryResult<Self> {
    let mut terms = filter
      .filters
      .iter()
      .map(|filter| Self::compile(dataset, filter))
      .collect::<QueryResult<Vec<_>>>()?;
    if let Some(extra) = &filter.extra_filter
      && !extra.trim().is_empty()
    {
      let (name, operator, value) = extra_term(extra)?;
      terms.push(Self::test(dataset, name, operator, value.as_deref(), Mode::Simple)?);
    }
    Ok(Self::And(terms))
  }

  fn compile(dataset: Option<&'a Dataset>, filter: &Filter) -> QueryResult<Self> {
    match filter {
      Filter::And(terms) | Filter::Or(terms) => {
        if terms.is_empty() {
          return Err("empty AND/OR filter group".into());
        }
        let compiled = terms
          .iter()
          .map(|term| Self::compile(dataset, term))
          .collect::<QueryResult<_>>()?;
        Ok(if matches!(filter, Filter::And(_)) {
          Self::And(compiled)
        } else {
          Self::Or(compiled)
        })
      }
      Filter::Simple(term) => Self::test(
        dataset,
        &term.column_name,
        &term.operator,
        term.value.as_deref(),
        Mode::Simple,
      ),
      Filter::CaseInsensitive(term) => Self::test(
        dataset,
        &term.column_name,
        &term.operator,
        term.value.as_deref(),
        Mode::CaseInsensitive,
      ),
      Filter::Round(term) => Self::test(
        dataset,
        &term.column_name,
        &term.operator,
        term.value.as_deref(),
        Mode::Round(term.precision.as_deref()),
      ),
      Filter::Date(term) => Self::test(
        dataset,
        &term.column_name,
        &term.operator,
        term.value.as_deref(),
        Mode::Date(term.format.as_deref()),
      ),
    }
  }

  fn test(
    dataset: Option<&'a Dataset>,
    name: &str,
    operator: &str,
    value: Option<&str>,
    mode: Mode<'_>,
  ) -> QueryResult<Self> {
    let field = Field::resolve(dataset, name)?;
    let operator = Operator::parse(operator)?;
    Ok(Self::Test(field, Test::new(field.kind(), mode, operator, value)?))
  }

  pub(super) fn matches(&self, record: &Record) -> bool {
    match self {
      Self::And(terms) => terms.iter().all(|term| term.matches(record)),
      Self::Or(terms) => terms.iter().any(|term| term.matches(record)),
      Self::Test(field, test) => test.matches(field.cell(record)),
    }
  }
}

#[derive(Clone, Copy)]
enum Mode<'a> {
  Simple,
  CaseInsensitive,
  Round(Option<&'a str>),
  Date(Option<&'a str>),
}

#[derive(Clone, Copy)]
pub(super) enum Operator {
  Eq,
  Ne,
  Lt,
  Le,
  Gt,
  Ge,
  Like,
  NotLike,
  IsNull,
  IsNotNull,
}

impl Operator {
  fn parse(operator: &str) -> QueryResult<Self> {
    Ok(match operator.trim().to_ascii_uppercase().as_str() {
      "=" => Self::Eq,
      "!=" | "<>" => Self::Ne,
      "<" => Self::Lt,
      "<=" => Self::Le,
      ">" => Self::Gt,
      ">=" => Self::Ge,
      "LIKE" => Self::Like,
      "NOT LIKE" => Self::NotLike,
      "IS NULL" => Self::IsNull,
      "IS NOT NULL" => Self::IsNotNull,
      _ => return Err(format!("unsupported filter operator: {operator}")),
    })
  }

  const fn compare(self, comparison: Ordering) -> bool {
    match self {
      Self::Eq => comparison.is_eq(),
      Self::Ne => comparison.is_ne(),
      Self::Lt => comparison.is_lt(),
      Self::Le => comparison.is_le(),
      Self::Gt => comparison.is_gt(),
      Self::Ge => comparison.is_ge(),
      _ => false,
    }
  }
}

pub(super) enum Test {
  Null(bool),
  Text(Operator, String, bool),
  Number(Operator, i128, i128),
  Date(Operator, NaiveDateTime),
  Boolean(Operator, bool),
}

impl Test {
  fn new(kind: Kind, mode: Mode<'_>, operator: Operator, value: Option<&str>) -> QueryResult<Self> {
    let (kind, insensitive, step, format) = match mode {
      Mode::Simple => (kind, false, 1, None),
      Mode::CaseInsensitive if matches!(kind, Kind::Text | Kind::Unknown) => (Kind::Text, true, 1, None),
      Mode::Round(precision) if matches!(kind, Kind::Number | Kind::Unknown) => {
        (Kind::Number, false, rounding_step(precision)?, None)
      }
      Mode::Date(format) if matches!(kind, Kind::Date | Kind::Unknown) => {
        (Kind::Date, false, 1, format.map(date_format).transpose()?)
      }
      _ => return Err("filter type does not match the column".into()),
    };
    if matches!(operator, Operator::IsNull | Operator::IsNotNull) {
      if value.is_some() {
        return Err("NULL checks do not take a Value".into());
      }
      return Ok(Self::Null(matches!(operator, Operator::IsNull)));
    }
    let value = value.ok_or("comparison requires a Value")?;
    if matches!(operator, Operator::Like | Operator::NotLike) && !matches!(kind, Kind::Text | Kind::Unknown) {
      return Err("LIKE requires a text column".into());
    }
    Ok(match kind {
      Kind::Text | Kind::Unknown => Self::Text(operator, case_key(value, insensitive), insensitive),
      Kind::Number => Self::Number(
        operator,
        decimal(value, matches!(mode, Mode::Round(_)).then_some(step))?,
        step,
      ),
      Kind::Date => Self::Date(operator, date(value, format)?),
      Kind::Boolean => Self::Boolean(operator, boolean(value)?),
    })
  }

  fn matches(&self, cell: Option<Cell>) -> bool {
    match (self, cell) {
      (Self::Null(want_null), cell) => *want_null == cell.is_none(),
      (Self::Text(op, target, insensitive), Some(Cell::Text(text))) => {
        let text = case_key(text, *insensitive);
        match op {
          Operator::Like => like(&text, target),
          Operator::NotLike => !like(&text, target),
          _ => op.compare(text.cmp(target)),
        }
      }
      (Self::Number(op, target, step), Some(Cell::Number(number))) => {
        op.compare(rounded(number * SCALE, *step).cmp(target))
      }
      (Self::Date(op, target), Some(Cell::Date(date))) => op.compare(date.cmp(target)),
      (Self::Boolean(op, target), Some(Cell::Text(text))) => {
        boolean(text).is_ok_and(|actual| op.compare(actual.cmp(target)))
      }
      _ => false,
    }
  }
}

fn boolean(value: &str) -> QueryResult<bool> {
  match value.to_ascii_lowercase().as_str() {
    "true" | "1" => Ok(true),
    "false" | "0" => Ok(false),
    _ => Err(format!("invalid boolean: {value}")),
  }
}

fn case_key(text: &str, insensitive: bool) -> String {
  if insensitive {
    text.to_uppercase()
  } else {
    text.to_owned()
  }
}

fn like(text: &str, pattern: &str) -> bool {
  let mut text = text.chars();
  let mut pattern = pattern.chars().peekable();
  let mut wildcard: Option<(Chars<'_>, Peekable<Chars<'_>>)> = None;
  loop {
    match (text.clone().next(), pattern.peek()) {
      (_, Some('%')) => {
        pattern.next();
        wildcard = Some((text.clone(), pattern.clone()));
      }
      (Some(actual), Some(expected)) if *expected == '_' || *expected == actual => {
        text.next();
        pattern.next();
      }
      (None, None) => return true,
      _ => {
        let Some((remaining, after_wildcard)) = &mut wildcard else {
          return false;
        };
        if remaining.next().is_none() {
          return false;
        }
        text = remaining.clone();
        pattern = after_wildcard.clone();
      }
    }
  }
}

const DIGITS: i32 = 18;
pub(super) const SCALE: i128 = 1_000_000_000_000_000_000;

fn decimal(value: &str, round_at: Option<i128>) -> QueryResult<i128> {
  let invalid = || format!("invalid number: {value}");
  let value = value.trim();
  let negative = value.starts_with('-');
  let unsigned = value.strip_prefix(['-', '+']).unwrap_or(value);
  let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
  let exponent: i32 = exponent.parse().map_err(|_| invalid())?;
  let (whole, fraction) = mantissa.split_once(['.', ',']).unwrap_or((mantissa, ""));
  if (whole.is_empty() && fraction.is_empty())
    || !whole.bytes().chain(fraction.bytes()).all(|byte| byte.is_ascii_digit())
  {
    return Err(invalid());
  }
  let step = round_at.unwrap_or(1);
  let precision = i64::from(DIGITS) - i64::from(step.ilog10());
  let cutoff = i64::try_from(whole.len()).map_err(|_| invalid())? + i64::from(exponent) + precision;
  if cutoff < 0 && round_at.is_some() {
    // Even the first significant digit is below half a unit at this precision.
    return Ok(0);
  }
  let kept = usize::try_from(cutoff.max(0)).map_err(|_| invalid())?;
  let mut digits = whole.bytes().chain(fraction.bytes());
  // Only the retained digits have to fit. The first discarded digit decides
  // rounding, so the internal 18-place scale cannot introduce a second rounding.
  let mut units = digits
    .by_ref()
    .take(kept)
    .try_fold(0_i128, |value, digit| {
      value.checked_mul(10)?.checked_add(i128::from(digit - b'0'))
    })
    .ok_or_else(invalid)?;
  if round_at.is_some() {
    if digits.next().is_some_and(|digit| digit >= b'5') {
      units = units.checked_add(1).ok_or_else(invalid)?;
    }
  } else if digits.any(|digit| digit != b'0') {
    return Err(invalid());
  }
  let trailing_zeros = kept.saturating_sub(whole.len() + fraction.len());
  if units != 0 && trailing_zeros > 0 {
    units = u32::try_from(trailing_zeros)
      .ok()
      .and_then(|zeros| 10_i128.checked_pow(zeros))
      .and_then(|factor| units.checked_mul(factor))
      .ok_or_else(invalid)?;
  }
  let magnitude = units.checked_mul(step).ok_or_else(invalid)?;
  Ok(if negative { -magnitude } else { magnitude })
}

pub(super) fn rounding_step(precision: Option<&str>) -> QueryResult<i128> {
  let Some(precision) = precision else {
    return Ok(1);
  };
  let exponent = precision
    .parse::<i32>()
    .ok()
    .and_then(|digits| DIGITS.checked_sub(digits))
    .and_then(|exponent| u32::try_from(exponent).ok())
    .filter(|exponent| *exponent <= 36)
    .ok_or_else(|| format!("unsupported Precision: {precision}"))?;
  Ok(10_i128.pow(exponent))
}

pub(super) const fn rounded(value: i128, step: i128) -> i128 {
  let base = value / step * step;
  if (value % step).abs() * 2 >= step {
    base + value.signum() * step
  } else {
    base
  }
}

fn date_format(format: &str) -> QueryResult<&'static str> {
  match format.to_ascii_uppercase().as_str() {
    "DD/MM/YYYY" => Ok("%d/%m/%Y"),
    "DD/MM/YYYY HH24:MI:SS" => Ok("%d/%m/%Y %H:%M:%S"),
    "DD.MM.YYYY" => Ok("%d.%m.%Y"),
    "DD.MM.YYYY HH24:MI:SS" => Ok("%d.%m.%Y %H:%M:%S"),
    "YYYY-MM-DD" => Ok("%Y-%m-%d"),
    "YYYY-MM-DD HH24:MI:SS" => Ok("%Y-%m-%d %H:%M:%S"),
    _ => Err(format!("unsupported date Format: {format}")),
  }
}

fn date(value: &str, format: Option<&str>) -> QueryResult<NaiveDateTime> {
  let defaults = ["%d/%m/%Y", "%d/%m/%Y %H:%M:%S", "%d.%m.%Y", "%Y-%m-%d"];
  let formats = format.as_ref().map_or(defaults.as_slice(), std::slice::from_ref);
  formats
    .iter()
    .find_map(|format| {
      NaiveDateTime::parse_from_str(value, format).ok().or_else(|| {
        NaiveDate::parse_from_str(value, format)
          .ok()
          .map(|date| NaiveDateTime::new(date, NaiveTime::MIN))
      })
    })
    // Chrono allows year zero and represents a leap second as an oversized
    // nanosecond value on second 59. Termnav uses ordinary calendar dates/times.
    .filter(|date| (1..=9999).contains(&date.year()) && date.nanosecond() < 1_000_000_000)
    .ok_or_else(|| format!("invalid date: {value}"))
}

// A single column comparison, not a SQL fragment. Compound expressions belong in AND/OR.
fn extra_term(extra: &str) -> QueryResult<(&str, &'static str, Option<String>)> {
  let invalid = || format!("unsupported ExtraFilter expression: {extra}");
  let extra = extra.trim();
  let boundary = extra
    .find(|ch: char| !(ch.is_ascii_alphanumeric() || "_#$".contains(ch)))
    .ok_or_else(invalid)?;
  let (column, tail) = extra.split_at(boundary);
  let tail = tail.trim_start();
  let (operator, value) = ["<=", ">=", "!=", "<>", "=", "<", ">"]
    .iter()
    .find_map(|&operator| tail.strip_prefix(operator).map(|value| (operator, value.trim_start())))
    .or_else(|| {
      ["IS NOT NULL", "IS NULL", "NOT LIKE", "LIKE"]
        .into_iter()
        .find_map(|operator| {
          let prefix = tail.get(..operator.len())?;
          let value = tail.get(operator.len()..)?;
          (prefix.eq_ignore_ascii_case(operator) && (value.is_empty() || value.starts_with(char::is_whitespace)))
            .then_some((operator, value.trim_start()))
        })
    })
    .ok_or_else(invalid)?;
  let literal = if matches!(operator, "IS NULL" | "IS NOT NULL") && value.is_empty() {
    None
  } else if let Some(quoted) = value.strip_prefix('\'') {
    Some(quoted_literal(quoted).ok_or_else(invalid)?)
  } else if decimal(value, None).is_ok() || boolean(value).is_ok() {
    Some(value.to_owned())
  } else {
    return Err(invalid());
  };
  Ok((column, operator, literal))
}

fn quoted_literal(quoted: &str) -> Option<String> {
  let mut chars = quoted.chars().peekable();
  let mut literal = String::new();
  while let Some(ch) = chars.next() {
    if ch == '\'' && chars.next_if_eq(&'\'').is_none() {
      return chars.next().is_none().then_some(literal);
    }
    literal.push(ch);
  }
  None
}
