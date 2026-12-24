use quick_xml::{Reader, events::Event};

use crate::demo::query::QueryResult;

#[derive(Clone, Copy)]
enum Node {
  Request,
  Rows,
  Count,
  Statistics,
  Sum,
  Job,
  Filter,
  Leaf(&'static [&'static str]),
  Refs,
  Classes,
  User,
  Logic,
  SumColumns,
  GroupColumns,
}

impl Node {
  const fn child(self, name: &[u8]) -> Option<Self> {
    match (self, name) {
      (Self::Request, b"ViewDataGet" | b"ViewDataGetCancelable") => Some(Self::Rows),
      (Self::Request, b"ViewDataCountGet" | b"ViewDataCountGetCancelable") => Some(Self::Count),
      (Self::Request, b"ViewDataStatisticsOnColumnGet" | b"ViewDataStatisticsOnColumnGetCancelable") => {
        Some(Self::Statistics)
      }
      (Self::Request, b"ViewDataSumColumnsGet" | b"ViewDataSumColumnsGetCancelable") => Some(Self::Sum),
      (
        Self::Request,
        b"ViewDataJobPing" | b"ViewDataCountJobPing" | b"ViewDataStatisticsOnColumnJobPing" | b"ViewDataJobDelete",
      ) => Some(Self::Job),
      (Self::Sum, b"Filter") => Some(Self::Filter),
      (Self::Sum, b"SumColumns") => Some(Self::SumColumns),
      (Self::Sum, b"GroupColumns") => Some(Self::GroupColumns),
      (Self::SumColumns, b"SumColumn") => Some(Self::Leaf(&["NameInView", "NameInSelect", "Precision"])),
      (Self::GroupColumns, b"GroupColumn") => Some(Self::Leaf(&["NameInView", "NameInSelect"])),
      (Self::Rows | Self::Count | Self::Statistics | Self::Filter, name) => Self::filter(name),
      (Self::Refs, b"ReferencingColumn") => Some(Self::Leaf(&["Name"])),
      (Self::Classes, b"ClassInfo") => Some(Self::Leaf(&["ClassID"])),
      (Self::User | Self::Logic, b"AND" | b"OR") => Some(Self::Logic),
      (Self::User | Self::Logic, b"SimpleFilter" | b"CaseInsensitiveFilter") => {
        Some(Self::Leaf(&["ColumnName", "Operator", "Value"]))
      }
      (Self::User | Self::Logic, b"RoundFilter") => Some(Self::Leaf(&["ColumnName", "Operator", "Value", "Precision"])),
      (Self::User | Self::Logic, b"DateFilter") => Some(Self::Leaf(&["ColumnName", "Operator", "Value", "Format"])),
      _ => None,
    }
  }

  const fn filter(name: &[u8]) -> Option<Self> {
    match name {
      b"ObjectFilter" => Some(Self::Leaf(&["ObjectID"])),
      b"CollectionFilter" => Some(Self::Leaf(&["CollectionID"])),
      b"ClassFilter" => Some(Self::Classes),
      b"ReferencingFilter" => Some(Self::Refs),
      b"UserFilter" => Some(Self::User),
      b"AdditionalFilterBind" => Some(Self::Leaf(&["Clause"])),
      _ => None,
    }
  }

  const fn attributes(self) -> &'static [&'static str] {
    match self {
      Self::Rows => &[
        "SessionID",
        "ClassID",
        "ViewShortName",
        "UseArchiveView",
        "Hint",
        "AllowTimestampMilliseconds",
        "RowsLimit",
        "OrderBy",
      ],
      Self::Count => &["SessionID", "ClassID", "ViewShortName", "UseArchiveView"],
      Self::Statistics => &[
        "SessionID",
        "ClassID",
        "ViewShortName",
        "UseArchiveView",
        "ColumnName",
        "Precision",
      ],
      Self::Sum => &[
        "SessionID",
        "ClassID",
        "ViewShortName",
        "UseArchiveView",
        "AllowTimestampMilliseconds",
        "GroupBy",
      ],
      Self::Job => &["SessionID", "Job"],
      Self::Filter => &["SessionID"],
      Self::Refs => &["ReferencingObjectID"],
      Self::User => &["ExtraFilter"],
      Self::Leaf(attributes) => attributes,
      Self::Request | Self::Classes | Self::Logic | Self::SumColumns | Self::GroupColumns => &[],
    }
  }
}

// The library's deserializer tolerates unknown fields in several query models.
// Check the mock's wire subset before relying on the typed request.
pub(in crate::representation::routes) fn validate(xml: &str) -> QueryResult<bool> {
  let mut reader = Reader::from_str(xml);
  reader.config_mut().expand_empty_elements = true;
  reader.config_mut().trim_text(true);
  let mut stack = Vec::new();
  let mut recognized = false;
  let mut root_has_attributes = false;
  let mut doctype = false;
  loop {
    let event = match reader.read_event() {
      Ok(event) => event,
      Err(error) if recognized => return Err(error.to_string()),
      Err(_) => return Ok(false),
    };
    match event {
      Event::Start(element) if stack.is_empty() && !recognized => {
        if element.local_name().as_ref() != "Request" {
          return Ok(false);
        }
        root_has_attributes = element.name().as_ref() != "Request" || element.attributes().next().is_some();
        stack.push(Node::Request);
      }
      Event::Start(element) => {
        let local_name = element.local_name();
        let name = local_name.as_ref();
        let child = stack.last().and_then(|parent| parent.child(name.as_bytes()));
        let Some(child) = child else {
          return if recognized {
            Err(format!("unsupported element: {name}"))
          } else {
            Ok(false)
          };
        };
        if stack.len() == 1 && (recognized || root_has_attributes || doctype) {
          return Err("expected one view command in a plain Request envelope".into());
        }
        if element.name().as_ref() != name {
          return Err(format!(
            "namespaced view element is unsupported: {}",
            element.name().as_ref()
          ));
        }
        if stack.len() >= 32 {
          return Err("view filter nesting is too deep".into());
        }
        recognized = true;
        for attribute in element.attributes() {
          let attribute = attribute.map_err(|error| error.to_string())?;
          if !child.attributes().contains(&attribute.key.as_ref()) {
            return Err(format!("unsupported {} attribute: {}", name, attribute.key.as_ref()));
          }
        }
        stack.push(child);
      }
      Event::End(_) => {
        stack.pop();
      }
      Event::Decl(_) if stack.is_empty() && !recognized => {}
      Event::DocType(_) if stack.is_empty() && !recognized => doctype = true,
      Event::Comment(_) | Event::PI(_) => {}
      Event::Eof if !recognized || stack.is_empty() => return Ok(recognized),
      _ if recognized => return Err("unexpected content in view request".into()),
      _ => return Ok(false),
    }
  }
}
