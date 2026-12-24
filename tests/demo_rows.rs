use as2mca_mock::demo::{Value, catalog};

#[test]
fn customer_rows_support_the_demo_counts_and_reference_navigation() {
  let catalog = catalog().unwrap();
  let customers = catalog.view("CL_PRIV", "VW_CRIT_CL_PRIV").unwrap();
  let branches = catalog.view("BRANCH", "VW_CRIT_BRANCH").unwrap();
  let certificates = catalog.view("CERTIFIC_TYPE", "VW_CRIT_CERTIFIC_TYPE").unwrap();
  let contacts = catalog.view("CONTACTS", "VW_CRIT_CONTACTS").unwrap();
  assert!(catalog.view("UNRELATED", "VW_CRIT_CL_PRIV").is_none());
  assert!(catalog.view("CL_PRIV", "unrelated").is_none());
  assert_eq!(
    customers.rows().iter().map(|row| row.id).collect::<Vec<_>>(),
    (1001..=1030).collect::<Vec<_>>()
  );

  let north = &branches.rows()[0];
  assert_eq!(north.value("C_SHORTLABEL"), Some(Value::Text("Северный")));
  let northern_customers: Vec<_> = customers
    .rows()
    .iter()
    .filter(|row| matches!(row.value("C_SHORTLABEL"), Some(Value::Reference { id, .. }) if id == north.id))
    .collect();
  assert_eq!(northern_customers.len(), 6);
  assert_eq!(
    northern_customers
      .iter()
      .filter(|row| matches!(row.value("C_DEPEND_COUNT"), Some(Value::Number(count)) if count >= 1))
      .count(),
    3
  );

  let anna = &customers.rows()[0];
  assert_eq!(anna.class_id, "CL_PRIV");
  assert_eq!(anna.value("C_NAME"), Some(Value::Text("Анна Миронова")));
  assert_eq!(
    anna.value("C_SHORTLABEL"),
    Some(Value::Reference {
      id: 2001,
      label: "Северный"
    })
  );
  let Some(Value::Reference { id, label }) = anna.value("C_YNAME") else {
    panic!("Anna should reference a certificate type");
  };
  assert!(
    certificates
      .rows()
      .iter()
      .any(|row| row.id == id && row.value("C_NAME") == Some(Value::Text(label)))
  );
  let Some(Value::Collection { id, .. }) = anna.value("C_CONTACTS") else {
    panic!("Anna should reference a contacts collection");
  };
  assert_eq!(
    contacts
      .rows()
      .iter()
      .filter(|row| row.collection_id == Some(id))
      .count(),
    2
  );
}

#[test]
fn wire_rows_number_hidden_and_visible_columns_separately() {
  let customers = catalog().unwrap().view("CL_PRIV", "VW_CRIT_CL_PRIV").unwrap();
  for (name, reference, alias) in [
    ("U_1", None, "C_PN"),
    ("U_2", None, "CL_ID"),
    ("U_5", None, "C_ID"),
    ("C_1", Some("REF1"), "C_NAME"),
    ("C_2", Some("REF2"), "C_YNAME"),
    ("C_9", Some("REF9"), "C_CONTACTS"),
    ("C_12", Some("REF12"), "C_DEPEND_COUNT"),
    ("C_33", Some("REF33"), "C_SHORTLABEL"),
  ] {
    let column = customers.column(name).unwrap();
    assert_eq!(column.metadata.alias, alias, "{name}");
    assert_eq!(column.reference_name.as_deref(), reference, "{name}");
    assert_eq!(customers.column(alias).unwrap().wire_name, name);
  }
  assert_eq!(customers.column("REF33").unwrap().metadata.alias, "C_SHORTLABEL");

  let wire = customers.row_output(&customers.rows()[0]);
  let value = |name| {
    wire
      .row_item
      .iter()
      .find(|item| item.column_name == name)
      .map(|item| item.value.as_str())
  };
  for (name, expected) in [
    ("ID", "1001"),
    ("CLASS_ID", "CL_PRIV"),
    ("U_1", "1"),
    ("U_2", "1001"),
    ("C_1", "Анна Миронова"),
    ("REF2", "3001"),
    ("REF9", "6001"),
    ("C_12", "2"),
    ("REF33", "2001"),
    ("C_33", "Северный"),
  ] {
    assert_eq!(value(name), Some(expected), "{name}");
  }
  assert_eq!(value("REF11"), None, "unavailable relatives target");
  assert_eq!(value("C_8"), None, "null SNILS");
}
