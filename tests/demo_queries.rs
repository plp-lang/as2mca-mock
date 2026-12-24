use as2mca_api::{
  client::Client,
  error::Error,
  requests::{
    CollectionFilter, Filter, GroupColumn, GroupColumns, ObjectFilter, ReferencingColumn, ReferencingFilter,
    RoundFilter, SimpleFilter, SumColumn, SumColumns, UserFilter, ViewDataCountGet, ViewDataCountGetCancelable,
    ViewDataFilter, ViewDataGet, ViewDataGetCancelable, ViewDataStatisticsOnColumnGet,
    ViewDataStatisticsOnColumnGetCancelable, ViewDataSumColumnsGet, ViewDataSumColumnsGetCancelable,
  },
  responses::{Response, ResponseBody, Row},
};
use as2mca_mock::representation::app::app;

const CLASS: &str = "CL_PRIV";
const VIEW: &str = "VW_CRIT_CL_PRIV";
const SESSION: &str = "demo";

struct Server {
  task: tokio::task::JoinHandle<()>,
  url: String,
  client: Client,
}

impl Server {
  async fn start() -> Self {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/platform2mca/", listener.local_addr().unwrap());
    let router = app(None, None, "platform2mca", &[]).unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = Client::new(&url).unwrap();
    Self { task, url, client }
  }

  async fn raw(&self, command: &str) -> ResponseBody {
    let xml = reqwest::Client::new()
      .post(format!("{}api", self.url))
      .body(format!("<Request>{command}</Request>"))
      .send()
      .await
      .unwrap()
      .error_for_status()
      .unwrap()
      .text()
      .await
      .unwrap();
    quick_xml::de::from_str::<Response>(&xml).unwrap().body
  }
}

impl Drop for Server {
  fn drop(&mut self) {
    self.task.abort();
  }
}

fn cell<'a>(row: &'a Row, name: &str) -> &'a str {
  &row.row_item.iter().find(|item| item.column_name == name).unwrap().value
}

fn branch_filter() -> ReferencingFilter<'static> {
  ReferencingFilter {
    referencing_object_id: Some(2001),
    columns: vec![ReferencingColumn { name: Some("REF33") }],
  }
}

#[tokio::test]
async fn synchronous_rows_follow_object_and_collection_references() {
  let server = Server::start().await;
  let client = &server.client;
  let rows = client
    .view_data_get(&ViewDataGet {
      session_id: SESSION,
      class_id: CLASS,
      view_short_name: VIEW,
      order_by: Some("ID ASC"),
      rows_limit: Some(1),
      ..Default::default()
    })
    .await
    .unwrap();
  let [anna] = rows.as_slice() else {
    panic!("expected one row");
  };
  assert_eq!(cell(anna, "C_1"), "Анна Миронова");
  assert_eq!(cell(anna, "REF33"), "2001");
  let certificate = client
    .view_data_get(&ViewDataGet {
      session_id: SESSION,
      class_id: "CERTIFIC_TYPE",
      view_short_name: "VW_CRIT_CERTIFIC_TYPE",
      object_filter: Some(ObjectFilter {
        object_id: cell(anna, "REF2").parse().unwrap(),
      }),
      ..Default::default()
    })
    .await
    .unwrap();
  assert_eq!(certificate.len(), 1);
  assert_eq!(cell(&certificate[0], "C_1"), "Паспорт");
  let contacts = client
    .view_data_get(&ViewDataGet {
      session_id: SESSION,
      class_id: "CONTACTS",
      view_short_name: "VW_CRIT_CONTACTS",
      collection_filter: Some(CollectionFilter {
        collection_id: cell(anna, "REF9"),
      }),
      order_by: Some("ID DESC"),
      ..Default::default()
    })
    .await
    .unwrap();
  assert_eq!(
    contacts.iter().map(|row| cell(row, "ID")).collect::<Vec<_>>(),
    ["4002", "4001"]
  );
  assert_eq!(
    client
      .view_data_get(&ViewDataGet {
        session_id: SESSION,
        class_id: CLASS,
        view_short_name: "UNRELATED",
        ..Default::default()
      })
      .await
      .unwrap(),
    Vec::<Row>::new()
  );
  let missing = client
    .view_data_get_cancelable(&ViewDataGetCancelable {
      session_id: SESSION,
      class_id: CLASS,
      view_short_name: "UNRELATED",
      ..Default::default()
    })
    .await
    .unwrap();
  assert_eq!(missing.job, None);
  assert_eq!(missing.row, Vec::<Row>::new());
}

#[tokio::test]
async fn contacts_can_be_selected_by_their_owner_reference() {
  let server = Server::start().await;
  for (column, user_filter, expected) in [
    (None, None, ["4001", "4002"].as_slice()),
    (Some("C_OWNER_ID"), None, ["4001", "4002"].as_slice()),
    (Some("REF3"), Some("Телефон"), ["4002"].as_slice()),
  ] {
    let rows = server
      .client
      .view_data_get(&ViewDataGet {
        session_id: SESSION,
        class_id: "CONTACTS",
        view_short_name: "VW_CRIT_CONTACTS",
        referencing_filter: Some(ReferencingFilter {
          referencing_object_id: Some(1001),
          columns: column
            .into_iter()
            .map(|name| ReferencingColumn { name: Some(name) })
            .collect(),
        }),
        user_filter: user_filter.map(|value| UserFilter {
          extra_filter: None,
          filters: vec![Filter::Simple(SimpleFilter {
            column_name: "C_1",
            operator: "=",
            value: Some(value),
          })],
        }),
        ..Default::default()
      })
      .await
      .unwrap();
    assert_eq!(rows.iter().map(|row| cell(row, "ID")).collect::<Vec<_>>(), expected);
    for row in &rows {
      assert_eq!(cell(row, "C_3"), "1001");
      assert_eq!(cell(row, "REF3"), "1001");
    }
  }
}

#[tokio::test]
async fn round_filters_quantize_tiny_values_and_halfway_ties_at_request_precision() {
  let server = Server::start().await;
  for (value, operator, count) in [
    ("1e-19", "=", 3),
    ("0.004999999999999999999", "=", 3),
    ("0.005", ">=", 3),
    ("-0.004999999999999999999", "=", 3),
    ("-0.005", ">", 6),
  ] {
    let result = server
      .client
      .view_data_count_get(&ViewDataCountGet {
        session_id: SESSION,
        class_id: CLASS,
        view_short_name: VIEW,
        referencing_filter: Some(branch_filter()),
        user_filter: Some(UserFilter {
          extra_filter: None,
          filters: vec![Filter::Round(RoundFilter {
            column_name: "C_12",
            operator,
            value: Some(value),
            precision: Some("2"),
          })],
        }),
        ..Default::default()
      })
      .await;
    assert_eq!(result.unwrap(), Some(count), "{operator} {value}");
  }
}

#[tokio::test]
async fn date_filters_reject_year_zero_and_leap_seconds_before_matching() {
  let server = Server::start().await;
  for (value, format) in [
    ("01/01/0000", "DD/MM/YYYY"),
    ("20/09/2030 23:59:60", "DD/MM/YYYY HH24:MI:SS"),
  ] {
    let command = format!(
      r#"<ViewDataCountGet SessionID="{SESSION}" ClassID="{CLASS}" ViewShortName="{VIEW}"><ObjectFilter ObjectID="9999"/><UserFilter><DateFilter ColumnName="C_3" Operator="=" Value="{value}" Format="{format}"/></UserFilter></ViewDataCountGet>"#
    );
    assert!(matches!(server.raw(&command).await, ResponseBody::Error(_)), "{value}");
  }
}

#[tokio::test]
async fn count_combines_the_filial_back_reference_with_the_user_predicate() {
  let server = Server::start().await;
  let branch = branch_filter();
  let filter = UserFilter {
    extra_filter: Some("C_12 >= 1"),
    filters: vec![],
  };
  for (referencing_filter, user_filter, expected) in [
    (None, None, 30),
    (Some(branch.clone()), None, 6),
    (Some(branch), Some(filter), 3),
  ] {
    let req = ViewDataCountGet {
      session_id: SESSION,
      class_id: CLASS,
      view_short_name: VIEW,
      referencing_filter,
      user_filter,
      ..Default::default()
    };
    assert_eq!(server.client.view_data_count_get(&req).await.unwrap(), Some(expected));
  }
}

#[tokio::test]
async fn counts_distinguish_unknown_views_from_empty_known_selections() {
  let server = Server::start().await;
  for (view_short_name, expected) in [(VIEW, Some(0)), ("UNRELATED", None)] {
    let object_filter = Some(ObjectFilter { object_id: 9999 });
    let count = server
      .client
      .view_data_count_get(&ViewDataCountGet {
        session_id: SESSION,
        class_id: CLASS,
        view_short_name,
        object_filter,
        ..Default::default()
      })
      .await
      .unwrap();
    let cancelable = server
      .client
      .view_data_count_get_cancelable(&ViewDataCountGetCancelable {
        session_id: SESSION,
        class_id: CLASS,
        view_short_name,
        object_filter,
        ..Default::default()
      })
      .await
      .unwrap();
    assert_eq!(
      (count, cancelable.value, cancelable.job),
      (expected, expected, None),
      "{view_short_name}"
    );
  }
}

#[tokio::test]
async fn structured_predicates_use_typed_dates_numbers_nulls_and_cyrillic() {
  let server = Server::start().await;
  let filter = r#"
    <UserFilter><AND><OR>
      <CaseInsensitiveFilter ColumnName="C_1" Operator="LIKE" Value="ан_а %"/>
      <SimpleFilter ColumnName="C_1" Operator="LIKE" Value="дарья%"/>
      <SimpleFilter ColumnName="C_1" Operator="LIKE" Value="Дарья%"/>
      <SimpleFilter ColumnName="C_1" Operator="=" Value="Борис Каменев"/>
    </OR>
      <RoundFilter ColumnName="C_12" Operator="&gt;=" Value="1.49" Precision="0"/>
      <DateFilter ColumnName="C_3" Operator="IS NULL"/>
    </AND></UserFilter>"#;
  for (filter, expected) in [
    (filter, Some(1)),
    (
      r#"<UserFilter><DateFilter ColumnName="C_3" Operator="=" Value="20/09/2030 00:00:00" Format="DD/MM/YYYY HH24:MI:SS"/></UserFilter>"#,
      Some(6),
    ),
    (
      r#"<UserFilter><SimpleFilter ColumnName="C_1" Operator="LIKE" Value="дарья%"/></UserFilter>"#,
      Some(0),
    ),
    (
      r#"<UserFilter><SimpleFilter ColumnName="REF2" Operator="=" Value="3001"/></UserFilter>"#,
      Some(18),
    ),
    (
      r#"<ReferencingFilter ReferencingObjectID="2001"/><UserFilter><RoundFilter ColumnName="C_12" Operator="&gt;=" Value="1e0" Precision="2"/></UserFilter>"#,
      Some(3),
    ),
    (r#"<ClassFilter><ClassInfo ClassID="CONTACTS"/></ClassFilter>"#, Some(0)),
  ] {
    let command = format!(
      r#"<ViewDataCountGet SessionID="{SESSION}" ClassID="{CLASS}" ViewShortName="{VIEW}">{filter}</ViewDataCountGet>"#
    );
    let ResponseBody::Count(count) = server.raw(&command).await else {
      panic!("expected Count for {filter}");
    };
    assert_eq!(count.value, expected, "{filter}");
  }
}

#[tokio::test]
async fn aggregates_share_filters_and_return_typed_job_results() {
  let server = Server::start().await;
  let client = &server.client;
  let branch = branch_filter();
  let req = ViewDataStatisticsOnColumnGet {
    session_id: Some(SESSION),
    class_id: Some(CLASS),
    view_short_name: Some(VIEW),
    column_name: Some("C_12"),
    referencing_filter: Some(branch.clone()),
    ..Default::default()
  };
  let stats = client.view_data_statistics_on_column_get(&req).await.unwrap();
  assert_eq!(stats.count.as_deref(), Some("6"));
  assert_eq!(stats.sum.as_deref(), Some("6"));
  assert_eq!(stats.minimum.as_deref(), Some("0"));
  assert_eq!(stats.maximum.as_deref(), Some("3"));
  assert_eq!(stats.average.as_deref(), Some("1"));
  let pending = client
    .view_data_statistics_on_column_get_cancelable(&ViewDataStatisticsOnColumnGetCancelable {
      session_id: req.session_id,
      class_id: req.class_id,
      view_short_name: req.view_short_name,
      column_name: req.column_name,
      referencing_filter: req.referencing_filter,
      ..Default::default()
    })
    .await
    .unwrap();
  let job = pending.job.unwrap();
  let stats = client
    .view_data_statistics_on_column_job_ping(SESSION, job)
    .await
    .unwrap();
  assert_eq!(stats.job, None);
  assert_eq!(stats.sum.as_deref(), Some("6"));
  assert!(matches!(
    client.view_data_count_job_ping(SESSION, job).await,
    Err(Error::Api { .. })
  ));

  let sums = ViewDataSumColumnsGet {
    session_id: Some(SESSION),
    class_id: Some(CLASS),
    view_short_name: Some(VIEW),
    filter: Some(ViewDataFilter {
      referencing_filter: Some(branch),
      ..Default::default()
    }),
    sum_columns: Some(SumColumns {
      columns: vec![SumColumn {
        name_in_view: Some("C_12"),
        name_in_select: Some("TOTAL"),
        precision: Some("0"),
      }],
    }),
    group_columns: Some(GroupColumns {
      columns: vec![GroupColumn {
        name_in_view: Some("C_SHORTLABEL"),
        name_in_select: Some("BRANCH_LABEL"),
      }],
    }),
    ..Default::default()
  };
  let rows = client.view_data_sum_columns_get(&sums).await.unwrap();
  assert_eq!(rows.len(), 1);
  assert_eq!(cell(&rows[0], "BRANCH_LABEL"), "Северный");
  assert_eq!(cell(&rows[0], "TOTAL"), "6");
  let pending = client
    .view_data_sum_columns_get_cancelable(&ViewDataSumColumnsGetCancelable {
      session_id: sums.session_id,
      class_id: sums.class_id,
      view_short_name: sums.view_short_name,
      filter: sums.filter,
      sum_columns: sums.sum_columns,
      group_columns: sums.group_columns,
      ..Default::default()
    })
    .await
    .unwrap();
  let completed = client.view_data_job_ping(SESSION, pending.job.unwrap()).await.unwrap();
  assert_eq!(completed.row, rows);
}

#[tokio::test]
async fn grouped_sums_sort_numeric_totals_and_keep_all_groups() {
  let server = Server::start().await;
  let rows = server
    .client
    .view_data_sum_columns_get(&ViewDataSumColumnsGet {
      class_id: Some(CLASS),
      view_short_name: Some(VIEW),
      group_by: Some("TOTAL DESC"),
      sum_columns: Some(SumColumns {
        columns: vec![SumColumn {
          name_in_view: Some("C_12"),
          name_in_select: Some("TOTAL"),
          precision: None,
        }],
      }),
      group_columns: Some(GroupColumns {
        columns: vec![GroupColumn {
          name_in_view: Some("REF33"),
          name_in_select: Some("BRANCH_ID"),
        }],
      }),
      ..Default::default()
    })
    .await
    .unwrap();
  let totals = rows
    .iter()
    .map(|row| (cell(row, "BRANCH_ID"), cell(row, "TOTAL")))
    .collect::<Vec<_>>();
  assert_eq!(totals, [("2002", "12"), ("2001", "6"), ("2003", "5")]);
}

#[tokio::test]
async fn jobs_are_session_scoped_repeatable_deletable_and_bounded() {
  let server = Server::start().await;
  let client = &server.client;
  let req = ViewDataGetCancelable {
    session_id: SESSION,
    class_id: CLASS,
    view_short_name: VIEW,
    rows_limit: Some(2),
    ..Default::default()
  };
  let pending = client.view_data_get_cancelable(&req).await.unwrap();
  let job = pending.job.unwrap();
  assert_eq!(pending.row, Vec::<Row>::new());
  assert!(matches!(
    client.view_data_job_delete("other", job).await,
    Err(Error::Api { .. })
  ));
  assert!(matches!(
    client.view_data_job_ping("other", job).await,
    Err(Error::Api { .. })
  ));
  assert_eq!(client.view_data_job_ping(SESSION, job).await.unwrap().row.len(), 2);
  assert_eq!(client.view_data_job_ping(SESSION, job).await.unwrap().job, None);
  client.view_data_job_delete(SESSION, job).await.unwrap();
  assert!(matches!(
    client.view_data_job_ping(SESSION, job).await,
    Err(Error::Api { .. })
  ));
  let req = ViewDataCountGetCancelable {
    session_id: SESSION,
    class_id: CLASS,
    view_short_name: VIEW,
    ..Default::default()
  };
  let first = client.view_data_count_get_cancelable(&req).await.unwrap().job.unwrap();
  let mut last = first;
  for _ in 0..128 {
    last = client.view_data_count_get_cancelable(&req).await.unwrap().job.unwrap();
  }
  assert!(matches!(
    client.view_data_count_job_ping(SESSION, first).await,
    Err(Error::Api { .. })
  ));
  let complete = client.view_data_count_job_ping(SESSION, last).await.unwrap();
  assert_eq!((complete.job, complete.value), (None, Some(30)));
}

#[tokio::test]
async fn unsupported_filters_and_options_return_protocol_errors_even_without_matches() {
  let server = Server::start().await;
  for (attributes, filter) in [
    ("", r#"<AdditionalFilterBind Clause="1=1"/>"#),
    ("", r#"<UndocumentedFilter Value="42"/>"#),
    (r#" UnknownOption="true""#, ""),
    (r#" UseArchiveView="true""#, ""),
    (
      "",
      r#"<ObjectFilter ObjectID="9999"/><UserFilter ExtraFilter="C_12 &gt;= 1 OR 1=1"/>"#,
    ),
    (
      "",
      r#"<UserFilter><OR><SimpleFilter ColumnName="ID" Operator="&gt;" Value="0"/><SimpleFilter ColumnName="ID" Operator="IN" Value="1"/></OR></UserFilter>"#,
    ),
    (
      "",
      r#"<UserFilter><DateFilter ColumnName="C_3" Operator="=" Format="UNKNOWN" Value="20/09/2030"/></UserFilter>"#,
    ),
    (
      "",
      r#"<ReferencingFilter ReferencingObjectID="2001"><ReferencingColumn Name="REF1"/></ReferencingFilter>"#,
    ),
  ] {
    let command = format!(
      r#"<ViewDataCountGet SessionID="{SESSION}" ClassID="{CLASS}" ViewShortName="{VIEW}"{attributes}>{filter}</ViewDataCountGet>"#
    );
    assert!(
      matches!(server.raw(&command).await, ResponseBody::Error(_)),
      "{command}"
    );
  }
  let namespaced = r#"<api:ViewDataCountGet xmlns:api="urn:other" SessionID="demo" ClassID="CL_PRIV" ViewShortName="VW_CRIT_CL_PRIV"/>"#;
  assert!(matches!(server.raw(namespaced).await, ResponseBody::Error(_)));
}
