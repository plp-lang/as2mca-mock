use as2mca_api::responses::{Columns, Response, ResponseBody};
use as2mca_mock::{infrastructure::cache::DiskCacheManager, representation::app::app};
use axum::{
  Router,
  body::{Body, to_bytes},
  http::{Request, StatusCode, header},
};
use tower::ServiceExt;

async fn command(router: &Router, command: &str) -> ResponseBody {
  let request = Request::post("/platform2mca/api")
    .header(header::CONTENT_TYPE, "text/xml")
    .body(Body::from(format!("<Request>{command}</Request>")))
    .unwrap();
  let response = router.clone().oneshot(request).await.unwrap();
  assert_eq!(response.status(), StatusCode::OK);
  let xml = to_bytes(response.into_body(), usize::MAX).await.unwrap();
  quick_xml::de::from_reader::<_, Response>(xml.as_ref()).unwrap().body
}

#[tokio::test]
async fn mock_catalog_is_discoverable_through_types_guides_and_class_views() {
  let router = app(None, None, "platform2mca", &[]).unwrap();
  let ResponseBody::Types(types) = command(&router, r#"<TypesGet SessionID="demo"/>"#).await else {
    panic!("expected Types");
  };
  assert!(types.body.iter().any(|class| class.id == "CL_PRIV"));
  let ResponseBody::Guides(guides) = command(&router, r#"<GuidesGet SessionID="demo"/>"#).await else {
    panic!("expected Guides");
  };
  let ResponseBody::GuidesGroups(groups) = command(&router, r#"<GuidesGroupsGet SessionID="demo"/>"#).await else {
    panic!("expected GuidesGroups");
  };
  for id in ["BRANCH", "CERTIFIC_TYPE"] {
    let guide = guides.body.iter().find(|class| class.id == id).unwrap();
    assert!(
      groups
        .body
        .iter()
        .any(|group| Some(&group.id) == guide.group_id.as_ref())
    );
  }
  let ResponseBody::Class(class) = command(&router, r#"<ClassGet SessionID="demo" ClassID="CL_PRIV"/>"#).await else {
    panic!("expected CL_PRIV");
  };
  let ResponseBody::Classes(classes) = command(
    &router,
    r#"<ClassesGet SessionID="demo"><ClassInfo ClassID="missing"/><ClassInfo ClassID="CL_PRIV"/></ClassesGet>"#,
  )
  .await
  else {
    panic!("expected Classes");
  };
  assert_eq!(classes.body, [class]);
  for (class, id, name) in [
    ("CL_PRIV", 3616, "VW_CRIT_CL_PRIV"),
    ("BRANCH", 3617, "VW_CRIT_BRANCH"),
    ("CERTIFIC_TYPE", 3618, "VW_CRIT_CERTIFIC_TYPE"),
    ("CONTACTS", 3619, "VW_CRIT_CONTACTS"),
  ] {
    let ResponseBody::Views(views) = command(
      &router,
      &format!(r#"<ClassViewsGet SessionID="demo" ClassID="{class}"/>"#),
    )
    .await
    else {
      panic!("expected Views");
    };
    let [view] = views.body.as_slice() else {
      panic!("expected a single view for {class}");
    };
    assert!(view.is_default);
    assert_eq!((view.id, view.short_name.as_str()), (id, name));
  }
}

#[tokio::test]
async fn mock_view_columns_preserve_the_cached_schema() {
  let router = app(None, None, "platform2mca", &[]).unwrap();
  let ResponseBody::Columns(columns) = command(&router, r#"<ViewColumnsGet SessionID="demo" ViewID="3616"/>"#).await
  else {
    panic!("expected Columns");
  };
  assert_eq!(columns.body.len(), 45);
  let expected: Columns = quick_xml::de::from_str(include_str!("../src/demo/cl-priv-columns.xml")).unwrap();
  assert_eq!(columns, expected);
  for (pos, alias, qual, target) in [
    (4, "C_YNAME", "DOC.TYPE.NAME", "CERTIFIC_TYPE"),
    (13, "C_CONTACTS", "CONTACTS", "CONTACTS"),
    (42, "C_SHORTLABEL", "FILIAL.SHORTLABEL", "BRANCH"),
  ] {
    let column = &columns.body[pos - 1];
    assert_eq!(column.alias, alias);
    assert_eq!(column.qual.as_deref(), Some(qual));
    assert_eq!(column.target_class_id.as_deref(), Some(target));
  }
}

#[tokio::test]
async fn branch_backward_metadata_respects_object_and_reference_class() {
  let router = app(None, None, "platform2mca", &[]).unwrap();
  for (object, filter, count) in [
    (2001, "", 1),
    (2001, "CL_PRIV", 1),
    (2001, "CONTACTS", 0),
    (9999, "", 0),
  ] {
    let class_filter = if filter.is_empty() {
      String::new()
    } else {
      format!(r#" ReferenceClassID="{filter}""#)
    };
    let ResponseBody::BackwardReferences(references) = command(
      &router,
      &format!(r#"<ObjectBackwardReferencesGet SessionID="demo" ObjectID="{object}" ClassID="BRANCH"{class_filter}/>"#),
    )
    .await
    else {
      panic!("expected BackwardReferences");
    };
    assert_eq!(references.body.len(), count);
    if let Some(reference) = references.body.first() {
      assert_eq!(reference.class_id.as_deref(), Some("CL_PRIV"));
      assert_eq!(reference.qual.as_deref(), Some("FILIAL"));
      assert_eq!(reference.qual_name.as_deref(), Some("Филиал"));
    }
  }
}

#[tokio::test]
async fn cache_misses_and_unknown_mock_metadata_keep_generic_defaults() {
  let temp = tempfile::tempdir().unwrap();
  let cache = DiskCacheManager::new(temp.path().join("cache.redb")).unwrap();
  let cached = app(None, Some(cache), "platform2mca", &[]).unwrap();
  let mock = app(None, None, "platform2mca", &[]).unwrap();
  for (router, class, view) in [(cached, "CL_PRIV", 3616), (mock, "missing", 0)] {
    assert!(matches!(
      command(&router, &format!(r#"<ClassGet SessionID="demo" ClassID="{class}"/>"#)).await,
      ResponseBody::NotFound(_)
    ));
    assert!(matches!(
      command(&router, &format!(r#"<ViewColumnsGet SessionID="demo" ViewID="{view}"/>"#)).await,
      ResponseBody::Columns(columns) if columns.body.is_empty()
    ));
  }
}
