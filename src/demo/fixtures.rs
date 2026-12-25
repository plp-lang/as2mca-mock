use as2mca_api::responses::{Align, Class, Column, ColumnBase, Columns, Flags, Invisible, View};
use chrono::NaiveDate;
use quick_xml::DeError;

use super::{Catalog, Dataset, Record, Value};

const CUSTOMERS: &str = "CL_PRIV";
const BRANCHES: &str = "BRANCH";
const CERTIFICATES: &str = "CERTIFIC_TYPE";
const CONTACTS: &str = "CONTACTS";
pub const GUIDE_GROUP: &str = "DEMO_GUIDES";

const BRANCH_LABELS: [(i64, &str); 3] = [(2001, "Северный"), (2002, "Центральный"), (2003, "Южный")];
const CERTIFICATE_LABELS: [(i64, &str); 2] = [(3001, "Паспорт"), (3002, "Временное удостоверение")];
const CONTACT_COLLECTIONS: [(i64, &str); 2] = [(1001, "6001"), (1007, "6007")];

// Each entry supplies the name, branch index, and number of dependents.
const CLIENTS: [(&str, usize, i64); 30] = [
  ("Анна Миронова", 0, 2),
  ("Борис Каменев", 0, 0),
  ("Вера Сомова", 0, 1),
  ("Глеб Тихонов", 0, 0),
  ("Дарья Крылова", 0, 3),
  ("Егор Ветров", 0, 0),
  ("Жанна Лукина", 1, 1),
  ("Зоя Котова", 2, 0),
  ("Илья Воронов", 1, 2),
  ("Кира Орлова", 2, 0),
  ("Лев Быков", 1, 1),
  ("Майя Крылова", 2, 0),
  ("Нина Соколова", 1, 3),
  ("Олег Дроздов", 2, 0),
  ("Павел Лебедев", 1, 0),
  ("Раиса Белова", 2, 1),
  ("Семён Кузьмин", 1, 0),
  ("Тамара Денисова", 2, 2),
  ("Ульяна Громова", 1, 0),
  ("Фёдор Никитин", 2, 1),
  ("Эмма Горина", 1, 0),
  ("Юрий Сафонов", 2, 0),
  ("Яна Рябова", 1, 2),
  ("Артём Морозов", 2, 0),
  ("Валерия Ларина", 1, 1),
  ("Денис Березин", 2, 0),
  ("Ирина Зорина", 1, 2),
  ("Константин Белов", 2, 1),
  ("Марина Ежова", 1, 0),
  ("Роман Терехов", 2, 0),
];

pub(super) fn build() -> Result<Catalog, DeError> {
  let customer_columns: Columns = quick_xml::de::from_str(include_str!("cl-priv-columns.xml"))?;
  let [(anna, anna_collection), (other, other_collection)] = CONTACT_COLLECTIONS;
  let contact_rows = vec![
    contact(
      4001,
      anna,
      anna_collection,
      "Электронная почта",
      "anna.mironova@example.test",
    ),
    contact(4002, anna, anna_collection, "Телефон", "+1 202-555-0101"),
    contact(
      4003,
      other,
      other_collection,
      "Электронная почта",
      "zhanna.lukina@example.test",
    ),
  ];
  let customer_rows = CLIENTS
    .iter()
    .zip(0_i32..)
    .map(|(&(name, branch, dependents), offset)| customer(name, branch, dependents, offset, &contact_rows))
    .collect();
  let mut contact_owner = column("Владелец", "OWNER_ID", "C_OWNER_ID", ColumnBase::Number, 3);
  contact_owner.target_class_id = Some(CUSTOMERS.to_owned());

  Ok(Catalog {
    datasets: [
      Dataset::new(
        class(CUSTOMERS, "Клиенты — физические лица", false),
        view(3616, "VW_CRIT_CL_PRIV", "Полный список"),
        customer_columns.body,
        customer_rows,
      ),
      Dataset::new(
        class(BRANCHES, "Филиалы", true),
        view(3617, "VW_CRIT_BRANCH", "Полный список"),
        vec![column("Филиал", "SHORTLABEL", "C_SHORTLABEL", ColumnBase::String, 1)],
        lookup_rows(BRANCHES, "C_SHORTLABEL", &BRANCH_LABELS),
      ),
      Dataset::new(
        class(CERTIFICATES, "Виды удостоверений", true),
        view(3618, "VW_CRIT_CERTIFIC_TYPE", "Полный список"),
        vec![column("Вид удостоверения", "NAME", "C_NAME", ColumnBase::String, 1)],
        lookup_rows(CERTIFICATES, "C_NAME", &CERTIFICATE_LABELS),
      ),
      Dataset::new(
        class(CONTACTS, "Контакты", false),
        view(3619, "VW_CRIT_CONTACTS", "Полный список"),
        vec![
          column("Вид контакта", "TYPE", "C_TYPE", ColumnBase::String, 1),
          column("Значение", "VALUE", "C_VALUE", ColumnBase::String, 2),
          contact_owner,
        ],
        contact_rows,
      ),
    ],
  })
}

fn customer(name: &'static str, branch: usize, dependents: i64, offset: i32, contacts: &[Record]) -> Record {
  let id = 1001 + i64::from(offset);
  let (branch_id, branch_label) = BRANCH_LABELS[branch];
  let mut values = vec![
    ("C_PN", Value::Number(1)),
    ("CL_ID", Value::Number(id)),
    ("C_ID", Value::Number(id)),
    ("C_NAME", Value::Text(name)),
    ("C_REGISTR_NUM", Value::Number(5001 + i64::from(offset))),
    ("C_DEPEND_COUNT", Value::Number(dependents)),
    (
      "C_SHORTLABEL",
      Value::Reference {
        id: branch_id,
        label: branch_label,
      },
    ),
  ];
  if let Some(date) = NaiveDate::from_ymd_opt(1975 + offset, 4, 12) {
    values.push(("C_DATE_PERS", Value::Date(date)));
  }
  if offset % 5 != 4 {
    let (id, label) = CERTIFICATE_LABELS[usize::from(offset % 4 == 3)];
    values.push(("C_YNAME", Value::Reference { id, label }));
    if let Some(date) = NaiveDate::from_ymd_opt(2030 + offset % 4, 9, 20) {
      values.push(("C_DOC#DATE_END", Value::Date(date)));
    }
  }
  if let Some(&(_, collection_id)) = CONTACT_COLLECTIONS.iter().find(|(owner, _)| *owner == id) {
    let size = contacts
      .iter()
      .filter(|row| row.collection_id == Some(collection_id))
      .count();
    values.push((
      "C_CONTACTS",
      Value::Collection {
        id: collection_id,
        size,
      },
    ));
  }
  Record {
    id,
    class_id: CUSTOMERS,
    collection_id: None,
    values,
  }
}

fn contact(id: i64, owner: i64, collection_id: &'static str, kind: &'static str, address: &'static str) -> Record {
  Record {
    id,
    class_id: CONTACTS,
    collection_id: Some(collection_id),
    values: vec![
      ("C_TYPE", Value::Text(kind)),
      ("C_VALUE", Value::Text(address)),
      ("C_OWNER_ID", Value::ReferenceId(owner)),
    ],
  }
}

fn lookup_rows(class_id: &'static str, alias: &'static str, labels: &[(i64, &'static str)]) -> Vec<Record> {
  labels
    .iter()
    .map(|&(id, label)| Record {
      id,
      class_id,
      collection_id: None,
      values: vec![(alias, Value::Text(label))],
    })
    .collect()
}

fn class(id: &str, name: &str, guide: bool) -> Class {
  Class {
    id: id.to_owned(),
    name: name.to_owned(),
    base_class_id: "STRUCTURE".into(),
    entity_id: id.to_owned(),
    is_kernel_type: false,
    class_interface: String::new(),
    flags: Flags::new([0; Flags::LEN]),
    menu_caption: Some(name.to_owned()),
    is_accessible: Some(true),
    pad_length: None,
    data_size: None,
    data_precision: None,
    properties: None,
    group_id: guide.then(|| GUIDE_GROUP.to_owned()),
  }
}

fn view(id: i64, short_name: &str, name: &str) -> View {
  View {
    id,
    short_name: short_name.to_owned(),
    name: name.to_owned(),
    is_default: true,
    properties: String::new(),
    distance: 0,
    object_rights: 0,
    to_printer: false,
    to_file: false,
    order_by: None,
    hints: None,
    cell_style_script: None,
    source_id: None,
    extension_id: None,
    filter_method_short_name: None,
    filter_method_properties: None,
  }
}

fn column(name: &str, qual: &str, alias: &str, base: ColumnBase, position: u32) -> Column {
  Column {
    name: name.to_owned(),
    qual: Some(qual.to_owned()),
    alias: alias.to_owned(),
    base,
    position,
    width: 24,
    align: Align::Left,
    is_invisible: Invisible::Visible,
    is_sizeable: true,
    ability_perform_operation: true,
    is_cell_style: None,
    is_editable: None,
    reference_id: None,
    target_class_id: None,
    reference_type: None,
    logging: None,
  }
}
