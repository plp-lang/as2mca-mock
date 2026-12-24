use as2mca_api::{
  requests::owned::RequestBody,
  responses::{
    BackwardReferences, Classes, Columns, Guides, GuidesGroup, GuidesGroups, NotFound, ResponseBody, Types, Views,
  },
};

use crate::demo::{Catalog, Dataset, GUIDE_GROUP};

pub mod queries;

pub(super) fn metadata(catalog: &Catalog, request: &RequestBody) -> Option<ResponseBody> {
  let classes = || catalog.datasets().iter().map(|dataset| &dataset.class);
  let response = match request {
    RequestBody::ClassGet(request) => catalog
      .dataset(&request.class_id)
      .map_or(ResponseBody::NotFound(NotFound {}), |dataset| {
        ResponseBody::Class(dataset.class.clone())
      }),
    RequestBody::ClassesGet(request) => ResponseBody::Classes(Classes {
      body: request
        .class_info
        .iter()
        .filter_map(|info| catalog.dataset(&info.class_id).map(|dataset| dataset.class.clone()))
        .collect(),
    }),
    RequestBody::TypesGet(_) => ResponseBody::Types(Types {
      body: classes().filter(|class| class.group_id.is_none()).cloned().collect(),
    }),
    RequestBody::GuidesGet(_) => ResponseBody::Guides(Guides {
      body: classes().filter(|class| class.group_id.is_some()).cloned().collect(),
    }),
    RequestBody::GuidesGroupsGet(_) => ResponseBody::GuidesGroups(GuidesGroups {
      body: vec![GuidesGroup {
        id: GUIDE_GROUP.to_owned(),
        name: "Демонстрационные справочники".to_owned(),
      }],
    }),
    RequestBody::ClassViewsGet(request) => ResponseBody::Views(Views {
      body: catalog
        .dataset(&request.class_id)
        .map(|dataset| dataset.view.clone())
        .into_iter()
        .collect(),
    }),
    RequestBody::ViewColumnsGet(request) => ResponseBody::Columns(Columns {
      body: catalog
        .view_by_id(request.view_id)
        .into_iter()
        .flat_map(Dataset::columns)
        .map(|column| column.metadata.clone())
        .collect(),
    }),
    RequestBody::ObjectBackwardReferencesGet(request) => ResponseBody::BackwardReferences(BackwardReferences {
      body: catalog.backward_references(
        &request.class_id,
        request.object_id,
        request.reference_class_id.as_deref(),
      ),
    }),
    _ => return None,
  };
  Some(response)
}
