use as2mca_api::{
  client::Client,
  requests::{
    self, XML_HEADER,
    owned::{self, Request, RequestBody},
  },
  responses::{
    Application, Attribute, AuthenticationURL, BackwardReferences, CheckResult, ChildClasses, Class, Classes,
    ClientScript, Columns, Controls, CoreInfo, DebugText, Done, Guides, GuidesGroups, HelpSystemInfo, Limit,
    LockResult, MethodFrame, MethodParameters, MethodResult, MethodVariables, Methods, NotFound,
    NovoAllowedCheckResult, ObjectClassAndArchiveKey, OptionInfo, PipeText, ProtocolInfo, Response as ResponseXML,
    ResponseBody, ServerInfo, Session, Setting, Settings, States, StreamData, SystemContextInfo, SystemInfo,
    Transitions, Types, User, UserContent, UserPrivileged, UserProfileProperty, Validate, ViewData, Views,
  },
};
use axum::{
  body::{Body, Bytes},
  extract::State,
  http::{
    HeaderMap, Response, StatusCode,
    header::{CONTENT_LENGTH, CONTENT_TYPE},
  },
  response::IntoResponse,
};
use chrono::{DateTime, Local};
use fake::Fake;
use serde::{Serialize, de::DeserializeOwned};
use tracing::warn;

use crate::{
  error::Error,
  infrastructure::config::args::build::{
    COMMIT_AUTHOR, COMMIT_DATE, COMMIT_HASH, COMMIT_TIMESTAMP, PKG_DESCRIPTION, PKG_VERSION, PROJECT_NAME,
  },
  representation::{
    app::AppState,
    middlewares::{jsessionid::JSessionId, war_path::WarPath},
  },
};

use super::{demo, replay};
use demo::queries;

macro_rules! replay_or {
  ($state:expr, $request_xml:expr, $fallback:expr) => {
    return match replay::exchange($state, $request_xml).await? {
      Some(response) => Ok(response),
      None => $fallback,
    }
  };
}

/// # Errors
#[allow(clippy::too_many_lines)]
pub async fn api(
  state: State<AppState>,
  WarPath(war_name): WarPath,
  JSessionId(session_id): JSessionId,
  body: Bytes,
) -> Result<Response<Body>, Error> {
  let body_str = std::str::from_utf8(body.as_ref())?;
  let catalog = state.demo_catalog()?;
  if let Some(catalog) = catalog {
    match queries::validate(body_str) {
      Ok(true) => {
        let result = quick_xml::de::from_str::<Request>(body_str)
          .map_err(|error| error.to_string())
          .and_then(|request| queries::run(catalog, &state.demo_jobs, &request.body));
        return match result {
          Ok(queries::Reply::Typed(body)) => xml_response(body),
          Ok(queries::Reply::Synchronous(data)) => xml_payload(data),
          Err(details) => mock_query_error(details),
        };
      }
      Err(details) => return mock_query_error(details),
      Ok(false) => {}
    }
  }
  let request: Request = match quick_xml::de::from_str(body_str) {
    Ok(req) => req,
    Err(err) => {
      if replay::is_view_query(body_str)
        && let Some(response) = replay::exchange(&state, body_str).await?
      {
        return Ok(response);
      }
      if let Ok(replay::LobRequest::Request { command }) = replay::lob_request(body_str) {
        match command {
          replay::LobCommand::Clob(_req) => {
            replay_or!(
              &state,
              body_str,
              Ok(replay::empty_response(r#"<CLOB CLOBContent=""/>"#))
            )
          }
          replay::LobCommand::Blob(_req) => {
            replay_or!(
              &state,
              body_str,
              Ok(replay::empty_response(r#"<BLOB BLOBContent=""/>"#))
            )
          }
          replay::LobCommand::Other => {}
        }
      }
      warn!(err = %err, body = %body_str, "XML deserialization error. The server API has changed and is incompatible with the current library version. Please open an issue in the project repository and include the details below.");
      return forward_unhandled_request(&state, body).await;
    }
  };

  let State(state) = state;
  if let Some(catalog) = catalog
    && let Some(body) = demo::metadata(catalog, &request.body)
  {
    return xml_response(body);
  }

  let body = match request.body {
    RequestBody::AuthenticationURLGet(req) => authentication_url_get(&state, req, &war_name)
      .await
      .map(ResponseBody::AuthenticationURL)?,
    RequestBody::ProtocolInfoGet(req) => protocol_info_get(&state, req).await.map(ResponseBody::ProtocolInfo)?,
    RequestBody::SessionInit(req) => ResponseBody::Session(session_init(&state, req, session_id)),
    RequestBody::Disconnect(req) => {
      if catalog.is_some() {
        state.demo_jobs.disconnect(&req.session_id);
      }
      ResponseBody::Done(disconnect(req))
    }
    RequestBody::UserProfilePropertyGet(req) => user_profile_property_get(&state, req)
      .await
      .map(ResponseBody::UserProfileProperty)?,
    RequestBody::UserBelongsGroupCheck(req) => user_belongs_group_check(&state, req)
      .await
      .map(ResponseBody::CheckResult)?,
    RequestBody::NovoAllowedCheck(req) => novo_allowed_check(&state, req)
      .await
      .map(ResponseBody::NovoAllowedCheckResult)?,
    RequestBody::SystemServerVersionGet(req) => system_server_version_get(&state, req)
      .await
      .map(ResponseBody::ServerInfo)?,
    RequestBody::SystemCoreInfoGet(req) => system_core_info_get(&state, req).await.map(ResponseBody::CoreInfo)?,
    RequestBody::SystemContextInfoGet(req) => system_context_info_get(&state, req)
      .await
      .map(ResponseBody::SystemContextInfo)?,
    RequestBody::UserInfoGet(req) => user_info_get(&state, req)
      .await
      .map(UserContent::Info)
      .map(ResponseBody::User)?,
    RequestBody::SystemUserPrivilegedGet(req) => system_user_privileged_get(&state, req)
      .await
      .map(UserContent::Privileged)
      .map(ResponseBody::User)?,
    RequestBody::SystemOptionEnabledCheck(req) => system_option_enabled_check(&state, req)
      .await
      .map(ResponseBody::OptionInfo)?,
    RequestBody::SystemSettingsGet(req) => system_settings_get(&state, req).await.map(ResponseBody::Settings)?,
    RequestBody::SystemSettingGet(req) => system_setting_get(&state, req).await.map(ResponseBody::Setting)?,
    RequestBody::SystemNetAddressSet(req) => system_net_address_set(&state, req).await.map(ResponseBody::Done)?,
    RequestBody::NetworkInformationSet(req) => network_information_set(&state, req).await.map(ResponseBody::Done)?,
    RequestBody::SystemInfoGet(req) => system_info_get(&state, req).await.map(ResponseBody::SystemInfo)?,
    RequestBody::SystemLimitGet(req) => system_limit_get(&state, req).await.map(ResponseBody::Limit)?,
    RequestBody::SystemContextGet(req) => system_context_get(&state, req).await.map(ResponseBody::Attribute)?,
    RequestBody::SystemApplicationNameGet(req) => system_application_name_get(&state, req)
      .await
      .map(ResponseBody::Application)?,
    RequestBody::ContextInformationAvailableCheck(req) => context_information_available_check(&state, req)
      .await
      .map(ResponseBody::CheckResult)?,
    RequestBody::SystemHelpSystemInfoGet(req) => system_help_system_info_get(&state, req)
      .await
      .map(ResponseBody::HelpSystemInfo)?,
    RequestBody::EmbeddedInteractionAvailableCheck(req) => embedded_interaction_available_check(&state, req)
      .await
      .map(ResponseBody::CheckResult)?,
    RequestBody::EmbeddedInteractionRequiredCheck(req) => embedded_interaction_required_check(&state, req)
      .await
      .map(ResponseBody::CheckResult)?,
    RequestBody::EmbeddedInteractionGetResource(req) => embedded_interaction_get_resource(&state, req)
      .await
      .map(ResponseBody::StreamData)?,
    RequestBody::EmbeddedInteractionPost(req) => {
      embedded_interaction_post(&state, req).await.map(ResponseBody::Done)?
    }
    RequestBody::EmbeddedInteractionGet(req) => embedded_interaction_get(&state, req)
      .await
      .map(ResponseBody::CheckResult)?,
    RequestBody::PipeTextGet(req) => pipe_text_get(&state, req).await.map(ResponseBody::PipeText)?,
    RequestBody::DebugTextGet(req) => debug_text_get(&state, req).await.map(ResponseBody::DebugText)?,
    RequestBody::TypesGet(req) => types_get(&state, req).await.map(ResponseBody::Types)?,
    RequestBody::GuidesGet(req) => guides_get(&state, req).await.map(ResponseBody::Guides)?,
    RequestBody::GuidesGroupsGet(req) => guides_groups_get(&state, req).await.map(ResponseBody::GuidesGroups)?,
    RequestBody::ClassesGet(req) => classes_get(&state, req).await.map(ResponseBody::Classes)?,
    RequestBody::ClassGet(req) => class_get(&state, req)
      .await?
      .map_or(ResponseBody::NotFound(NotFound {}), ResponseBody::Class),
    RequestBody::ClassNeedCollectionIDCheck(req) => class_need_collection_id_check(&state, req)
      .await
      .map(ResponseBody::CheckResult)?,
    RequestBody::ClassChildrenGet(req) => class_children_get(&state, req).await.map(ResponseBody::ChildClasses)?,
    RequestBody::ClassStatesGet(req) => class_states_get(&state, req).await.map(ResponseBody::States)?,
    RequestBody::ClassTransitionsGet(req) => class_transitions_get(&state, req)
      .await
      .map(ResponseBody::Transitions)?,
    RequestBody::ClassViewsGet(req) => class_views_get(&state, req).await.map(ResponseBody::Views)?,
    RequestBody::ClassMethodsGet(req) => class_methods_get(&state, req).await.map(ResponseBody::Methods)?,
    RequestBody::ViewColumnsGet(req) => view_columns_get(&state, req).await.map(ResponseBody::Columns)?,
    RequestBody::ViewDataGetCancelable(req) => {
      if let Some(response) = replay::exchange(&state, body_str).await? {
        return Ok(response);
      }
      let Some(data) = legacy_view_data(&state, &req.as_borrowed())? else {
        return Ok(replay::empty_response("<ViewData/>"));
      };
      ResponseBody::ViewData(data)
    }
    RequestBody::ViewDataGet(_) => replay_or!(&state, body_str, Ok(replay::empty_response("<Rows/>"))),
    RequestBody::ViewDataCountGet(_) => replay_or!(&state, body_str, Ok(replay::empty_response("<Count/>"))),
    RequestBody::ViewDataCountGetCancelable(_) => {
      replay_or!(&state, body_str, Ok(replay::empty_response("<CountCancelable/>")))
    }
    RequestBody::ViewDataStatisticsOnColumnGet(_) => {
      replay_or!(&state, body_str, Ok(replay::empty_response("<StatisticsOnColumn/>")))
    }
    RequestBody::ViewDataStatisticsOnColumnGetCancelable(_) => {
      replay_or!(
        &state,
        body_str,
        Ok(replay::empty_response("<StatisticsOnColumnCancelable/>"))
      )
    }
    RequestBody::ViewDataSumColumnsGet(_) => {
      replay_or!(&state, body_str, Ok(replay::empty_response("<Rows/>")))
    }
    RequestBody::ViewDataSumColumnsGetCancelable(_) => {
      replay_or!(&state, body_str, Ok(replay::empty_response("<ViewData/>")))
    }
    RequestBody::ViewDataJobPing(_)
    | RequestBody::ViewDataJobDelete(_)
    | RequestBody::ViewDataCountJobPing(_)
    | RequestBody::ViewDataStatisticsOnColumnJobPing(_) => replay_or!(&state, body_str, replay::missing_job()),
    RequestBody::ObjectStatesHistoryGet(_) => {
      replay_or!(&state, body_str, Ok(replay::empty_response("<StatesHistory/>")))
    }
    RequestBody::ObjectValuesHistoryGet(_) => {
      replay_or!(&state, body_str, Ok(replay::empty_response("<ValuesHistory/>")))
    }
    RequestBody::ObjectClassAndArchiveKeyGet(req) => object_class_and_archive_key_get(&state, req)
      .await
      .map(ResponseBody::ObjectClassAndArchiveKey)?,
    RequestBody::ObjectBackwardReferencesGet(req) => object_backward_references_get(&state, req)
      .await
      .map(ResponseBody::BackwardReferences)?,
    RequestBody::ObjectsLock(req) => objects_lock(&state, req).await.map(ResponseBody::LockResult)?,
    RequestBody::ObjectsUnlock(req) => objects_unlock(&state, req).await.map(ResponseBody::Done)?,
    RequestBody::MethodParametersGet(req) => method_parameters_get(&state, req)
      .await
      .map(ResponseBody::MethodParameters)?,
    RequestBody::MethodVariablesGet(req) => method_variables_get(&state, req)
      .await
      .map(ResponseBody::MethodVariables)?,
    RequestBody::MethodControlsGet(req) => method_controls_get(&state, req).await.map(ResponseBody::Controls)?,
    RequestBody::MethodClientScriptGet(req) => method_client_script_get(&state, req)
      .await
      .map(ResponseBody::ClientScript)?,
    RequestBody::MethodBegin(req) => method_begin(&state, req).await.map(ResponseBody::MethodFrame)?,
    RequestBody::MethodEnd(req) => method_end(&state, req).await.map(ResponseBody::MethodFrame)?,
    RequestBody::MethodValidateDefault(req) => {
      method_validate_default(&state, req).await.map(ResponseBody::Validate)?
    }
    RequestBody::MethodValidate(req) => method_validate(&state, req).await.map(ResponseBody::Validate)?,
    RequestBody::MethodExecute(req) => method_execute(&state, req).await.map(ResponseBody::Result)?,
    _ => return forward_unhandled_request(&state, body).await,
  };

  xml_response(body)
}

fn xml_response(body: ResponseBody) -> Result<Response<Body>, Error> {
  xml_payload(ResponseXML { body })
}

fn mock_query_error(details: String) -> Result<Response<Body>, Error> {
  Ok(crate::error::new_error("Invalid mock view query".into(), details)?.into_response())
}

fn xml_payload(data: impl Serialize) -> Result<Response<Body>, Error> {
  let body = XML_HEADER.to_owned() + &quick_xml::se::to_string(&data)?;

  let mut headers = HeaderMap::new();
  headers.insert(CONTENT_TYPE, "text/xml; charset=utf-8".parse()?);
  headers.insert(CONTENT_LENGTH, format!("{}", body.len()).parse()?);

  Ok((StatusCode::OK, headers, body).into_response())
}

async fn forward_unhandled_request(state: &AppState, body: Bytes) -> Result<Response<Body>, Error> {
  let Some(client) = &state.proxy else {
    return Ok(StatusCode::NOT_IMPLEMENTED.into_response());
  };

  let url = client.base_url.join("api")?;
  let body = client
    .reqwest
    .post(url)
    .body(body)
    .send()
    .await?
    .error_for_status()?
    .bytes()
    .await?;

  let mut headers = HeaderMap::new();
  headers.insert(CONTENT_TYPE, "text/xml; charset=utf-8".parse()?);
  headers.insert(CONTENT_LENGTH, body.len().to_string().parse()?);

  Ok((StatusCode::OK, headers, body).into_response())
}

/// # Errors
pub async fn not_found() -> Result<Response<Body>, Error> {
  Err(Error::PageNotFound)
}

async fn authentication_url_get(
  state: &AppState,
  _req: owned::AuthenticationURLGet,
  war_name: &str,
) -> Result<AuthenticationURL, Error> {
  cached(
    state,
    &["authentication_url_get"],
    move |client| async move {
      let url = client.authentication_url_get().await?;
      Ok(AuthenticationURL { url })
    },
    move || AuthenticationURL {
      url: format!("/{war_name}/authbasic"),
    },
  )
  .await
}

async fn protocol_info_get(state: &AppState, _req: owned::ProtocolInfoGet) -> Result<ProtocolInfo, Error> {
  cached(
    state,
    &["protocol_info_get"],
    move |client| async move {
      let version = client.protocol_info_get().await?;
      Ok(ProtocolInfo { version })
    },
    || ProtocolInfo {
      version: "9.54".to_string(),
    },
  )
  .await
}

fn session_init(state: &AppState, _req: owned::SessionInit, session_id: String) -> Session {
  let debug_pipe_name = state.proxy.as_ref().map_or_else(
    || format!("debug${:010}", (0..10_000_000_000).fake::<u64>()),
    |client| client.session.debug_pipe_name.clone(),
  );
  Session {
    session_id,
    debug_pipe_name,
  }
}

fn disconnect(_req: owned::Disconnect) -> Done {
  Done {}
}

async fn user_profile_property_get(
  state: &AppState,
  req: owned::UserProfilePropertyGet,
) -> Result<UserProfileProperty, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["user_profile_property_get", req.property_name],
    move |client| async move {
      let value = client
        .user_profile_property_get(req.session_id, req.property_name)
        .await?;
      Ok(UserProfileProperty { value })
    },
    || UserProfileProperty { value: String::new() },
  )
  .await
}

async fn user_belongs_group_check(state: &AppState, req: owned::UserBelongsGroupCheck) -> Result<CheckResult, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["user_belongs_group_check", req.group_id],
    move |client| async move {
      let value = client.user_belongs_group_check(req.session_id, req.group_id).await?;
      Ok(CheckResult { value })
    },
    || CheckResult { value: String::new() },
  )
  .await
}

async fn novo_allowed_check(state: &AppState, req: owned::NovoAllowedCheck) -> Result<NovoAllowedCheckResult, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["novo_allowed_check"],
    move |client| async move {
      let value = client.novo_allowed_check(req.session_id).await?;
      Ok(NovoAllowedCheckResult { value })
    },
    || NovoAllowedCheckResult { value: true },
  )
  .await
}

async fn system_server_version_get(state: &AppState, req: owned::SystemServerVersionGet) -> Result<ServerInfo, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["system_server_version_get"],
    move |client| async move {
      let version = client.system_server_version_get(req.session_id).await?;
      Ok(ServerInfo { version })
    },
    || ServerInfo {
      version: PKG_VERSION.to_string(),
    },
  )
  .await
}

async fn system_core_info_get(state: &AppState, req: owned::SystemCoreInfoGet) -> Result<CoreInfo, Error> {
  let req = req.as_borrowed();
  let aswar_date = DateTime::parse_from_str(COMMIT_DATE, "%Y-%m-%d %H:%M:%S %:z")?
    .format("%d/%m/%Y %H:%M:%S")
    .to_string();

  cached(
    state,
    &["system_core_info_get"],
    move |client| async move { client.system_core_info_get(req.session_id).await },
    move || CoreInfo {
      auditor: COMMIT_AUTHOR.to_string(),
      owner: COMMIT_AUTHOR.to_string(),
      version: PKG_VERSION.to_string(),
      build: COMMIT_TIMESTAMP.to_string(),
      revision: COMMIT_HASH.to_owned(),
      as_version: PKG_VERSION.to_string(),
      aswar_date,
    },
  )
  .await
}

async fn system_context_info_get(
  state: &AppState,
  req: owned::SystemContextInfoGet,
) -> Result<SystemContextInfo, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["system_context_info_get"],
    move |client| async move { client.system_context_info_get(req.session_id).await },
    || SystemContextInfo {
      system_date: Local::now().format("%d/%m/%Y").to_string(),
      system_name: PROJECT_NAME.to_owned(),
      system_info: PKG_DESCRIPTION.to_owned(),
    },
  )
  .await
}

async fn user_info_get(state: &AppState, req: owned::UserInfoGet) -> Result<User, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["user_info_get"],
    move |client| async move { client.user_info_get(req.session_id).await },
    || User {
      short_name: "TEST".to_owned(),
      name: "Тест Тест Тестович".to_owned(),
      properties: "|ADMIN|CONTEXT|PICKER|PROFILE DEFAULT|SESSION|".to_owned(),
    },
  )
  .await
}

async fn system_user_privileged_get(
  state: &AppState,
  req: owned::SystemUserPrivilegedGet,
) -> Result<UserPrivileged, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["system_user_privileged_get"],
    move |client| async move {
      let is_privileged = client.system_user_privileged_get(req.session_id).await?;
      Ok(UserPrivileged { is_privileged })
    },
    || UserPrivileged { is_privileged: true },
  )
  .await
}

async fn system_option_enabled_check(
  state: &AppState,
  req: owned::SystemOptionEnabledCheck,
) -> Result<OptionInfo, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["system_option_enabled_check", req.option_name],
    move |client| async move {
      let enabled = client
        .system_option_enabled_check(req.session_id, req.option_name)
        .await?;
      Ok(OptionInfo { enabled })
    },
    || OptionInfo { enabled: false },
  )
  .await
}

async fn system_settings_get(state: &AppState, req: owned::SystemSettingsGet) -> Result<Settings, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["system_settings_get"],
    move |client| async move {
      let body = client.system_settings_get(req.session_id).await?;
      Ok(Settings { body })
    },
    || Settings { body: vec![] },
  )
  .await
}

async fn system_setting_get(state: &AppState, req: owned::SystemSettingGet) -> Result<Setting, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["system_setting_get", req.name],
    move |client| async move {
      let value = client.system_setting_get(req.session_id, req.name).await?;
      Ok(Setting {
        name: req.name.to_owned(),
        value,
      })
    },
    move || Setting {
      name: req.name.to_owned(),
      value: None,
    },
  )
  .await
}

async fn system_net_address_set(state: &AppState, req: owned::SystemNetAddressSet) -> Result<Done, Error> {
  if let Some(client) = &state.proxy {
    client.as2mca.system_net_address_set(&req.as_borrowed()).await?;
  }
  Ok(Done {})
}

async fn network_information_set(state: &AppState, req: owned::NetworkInformationSet) -> Result<Done, Error> {
  if let Some(client) = &state.proxy {
    client.as2mca.network_information_set(&req.as_borrowed()).await?;
  }
  Ok(Done {})
}

async fn system_info_get(state: &AppState, req: owned::SystemInfoGet) -> Result<SystemInfo, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["system_info_get", req.parameter_name],
    move |client| async move {
      let value = client.system_info_get(req.session_id, req.parameter_name).await?;
      Ok(SystemInfo { value })
    },
    || SystemInfo { value: None },
  )
  .await
}

async fn system_limit_get(state: &AppState, req: owned::SystemLimitGet) -> Result<Limit, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["system_limit_get", req.limit_name],
    move |client| async move {
      let value = client.system_limit_get(req.session_id, req.limit_name).await?;
      Ok(Limit { value })
    },
    || Limit { value: String::new() },
  )
  .await
}

async fn system_context_get(state: &AppState, req: owned::SystemContextGet) -> Result<Attribute, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["system_context_get", req.namespace, req.attribute_name],
    move |client| async move {
      let value = client
        .system_context_get(req.session_id, req.namespace, req.attribute_name)
        .await?;
      Ok(Attribute { value })
    },
    || Attribute { value: None },
  )
  .await
}

async fn system_application_name_get(
  state: &AppState,
  req: owned::SystemApplicationNameGet,
) -> Result<Application, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["system_application_name_get"],
    move |client| async move {
      let name = client.system_application_name_get(req.session_id).await?;
      Ok(Application { name })
    },
    || Application {
      name: PROJECT_NAME.to_string(),
    },
  )
  .await
}

async fn context_information_available_check(
  state: &AppState,
  req: owned::ContextInformationAvailableCheck,
) -> Result<CheckResult, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["context_information_available_check"],
    move |client| async move {
      let value = client.context_information_available_check(req.session_id).await?;
      Ok(CheckResult { value })
    },
    || CheckResult { value: String::new() },
  )
  .await
}

async fn system_help_system_info_get(
  state: &AppState,
  req: owned::SystemHelpSystemInfoGet,
) -> Result<HelpSystemInfo, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["system_help_system_info_get"],
    move |client| async move {
      let items_count = client.system_help_system_info_get(req.session_id).await?;
      Ok(HelpSystemInfo { items_count })
    },
    || HelpSystemInfo { items_count: 0 },
  )
  .await
}

async fn embedded_interaction_available_check(
  state: &AppState,
  req: owned::EmbeddedInteractionAvailableCheck,
) -> Result<CheckResult, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["embedded_interaction_available_check"],
    move |client| async move {
      let value = client.embedded_interaction_available_check(req.session_id).await?;
      Ok(CheckResult { value })
    },
    || CheckResult { value: String::new() },
  )
  .await
}

async fn embedded_interaction_required_check(
  state: &AppState,
  req: owned::EmbeddedInteractionRequiredCheck,
) -> Result<CheckResult, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["embedded_interaction_required_check"],
    move |client| async move {
      let value = client.embedded_interaction_required_check(req.session_id).await?;
      Ok(CheckResult { value })
    },
    || CheckResult { value: String::new() },
  )
  .await
}

async fn embedded_interaction_get_resource(
  state: &AppState,
  req: owned::EmbeddedInteractionGetResource,
) -> Result<StreamData, Error> {
  let req = req.as_borrowed();
  let mut tags = vec!["embedded_interaction_get_resource"];
  if let Some(err) = req.error_response_type {
    tags.push(err);
  }

  cached(
    state,
    &tags,
    move |client| async move {
      let url = client
        .embedded_interaction_get_resource(req.session_id, req.error_response_type)
        .await?;
      Ok(StreamData { url })
    },
    || StreamData { url: String::new() },
  )
  .await
}

async fn embedded_interaction_post(state: &AppState, req: owned::EmbeddedInteractionPost) -> Result<Done, Error> {
  if let Some(client) = &state.proxy {
    client
      .as2mca
      .embedded_interaction_post(&req.session_id, req.request.as_deref().unwrap_or_default())
      .await?;
  }
  Ok(Done {})
}

async fn embedded_interaction_get(state: &AppState, req: owned::EmbeddedInteractionGet) -> Result<CheckResult, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["embedded_interaction_get"],
    move |client| async move {
      let value = client
        .embedded_interaction_get(req.session_id, req.request.unwrap_or_default())
        .await?;
      Ok(CheckResult { value })
    },
    || CheckResult { value: String::new() },
  )
  .await
}

async fn debug_text_get(state: &AppState, req: owned::DebugTextGet) -> Result<DebugText, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["debug_text_get", req.direction],
    move |client| async move {
      let value = client.debug_text_get(req.session_id, req.direction).await?;
      Ok(DebugText { value })
    },
    || DebugText { value: String::new() },
  )
  .await
}

async fn pipe_text_get(state: &AppState, req: owned::PipeTextGet) -> Result<PipeText, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["pipe_text_get"],
    move |client| async move {
      let value = client.pipe_text_get(req.session_id, req.pipe_name).await?;
      Ok(PipeText { value })
    },
    || PipeText { value: String::new() },
  )
  .await
}

async fn types_get(state: &AppState, req: owned::TypesGet) -> Result<Types, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["types_get"],
    move |client| async move {
      let body = client.types_get(req.session_id).await?;
      Ok(Types { body })
    },
    || Types { body: vec![] },
  )
  .await
}

async fn guides_get(state: &AppState, req: owned::GuidesGet) -> Result<Guides, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["guides_get"],
    move |client| async move {
      let body = client.guides_get(req.session_id).await?;
      Ok(Guides { body })
    },
    || Guides { body: vec![] },
  )
  .await
}

async fn guides_groups_get(state: &AppState, req: owned::GuidesGroupsGet) -> Result<GuidesGroups, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["guides_groups_get"],
    move |client| async move {
      let body = client.guides_groups_get(req.session_id).await?;
      Ok(GuidesGroups { body })
    },
    || GuidesGroups { body: vec![] },
  )
  .await
}

async fn classes_get(state: &AppState, req: owned::ClassesGet) -> Result<Classes, Error> {
  let req = &req.as_borrowed();
  let mut tags = vec!["classes_get"];
  tags.extend(req.class_info.iter().map(|class| class.class_id));

  cached(
    state,
    &tags,
    move |client| async move {
      let body = client.classes_get(req).await?;
      Ok(Classes { body })
    },
    || Classes { body: vec![] },
  )
  .await
}

async fn class_get(state: &AppState, req: owned::ClassGet) -> Result<Option<Class>, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["class_get", req.class_id],
    move |client| async move { client.class_get(req.session_id, req.class_id).await },
    || None::<Class>,
  )
  .await
}

async fn class_need_collection_id_check(
  state: &AppState,
  req: owned::ClassNeedCollectionIDCheck,
) -> Result<CheckResult, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["class_need_collection_id_check", req.class_id],
    move |client| async move {
      let value = client
        .class_need_collection_id_check(req.session_id, req.class_id)
        .await?;
      Ok(CheckResult { value })
    },
    || CheckResult { value: String::new() },
  )
  .await
}

async fn class_children_get(state: &AppState, req: owned::ClassChildrenGet) -> Result<ChildClasses, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["class_children_get", req.class_id],
    move |client| async move {
      let child_classes = client.class_children_get(req.session_id, req.class_id).await?;
      Ok(ChildClasses { child_classes })
    },
    || ChildClasses { child_classes: vec![] },
  )
  .await
}

async fn class_states_get(state: &AppState, req: owned::ClassStatesGet) -> Result<States, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["class_states_get", req.class_id],
    move |client| async move {
      let states = client.class_states_get(req.session_id, req.class_id).await?;
      Ok(States { states })
    },
    || States { states: vec![] },
  )
  .await
}

async fn class_transitions_get(state: &AppState, req: owned::ClassTransitionsGet) -> Result<Transitions, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["class_transitions_get", req.class_id],
    move |client| async move {
      let transitions = client.class_transitions_get(req.session_id, req.class_id).await?;
      Ok(Transitions { transitions })
    },
    || Transitions { transitions: vec![] },
  )
  .await
}

async fn class_methods_get(state: &AppState, req: owned::ClassMethodsGet) -> Result<Methods, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["class_methods_get", req.class_id],
    move |client| async move {
      let body = client.class_methods_get(req.session_id, req.class_id).await?;
      Ok(Methods { body })
    },
    || Methods { body: vec![] },
  )
  .await
}

async fn class_views_get(state: &AppState, req: owned::ClassViewsGet) -> Result<Views, Error> {
  let req = req.as_borrowed();
  cached(
    state,
    &["class_views_get", req.class_id],
    move |client| async move {
      let body = client.class_views_get(req.session_id, req.class_id).await?;
      Ok(Views { body })
    },
    || Views { body: vec![] },
  )
  .await
}

async fn view_columns_get(state: &AppState, req: owned::ViewColumnsGet) -> Result<Columns, Error> {
  let req = req.as_borrowed();
  let view_id_tag = req.view_id.to_string();

  cached(
    state,
    &["view_columns_get", &view_id_tag],
    move |client| async move {
      let body = client.view_columns_get(req.session_id, req.view_id).await?;
      Ok(Columns { body })
    },
    || Columns { body: vec![] },
  )
  .await
}

fn legacy_view_data(state: &AppState, req: &requests::ViewDataGetCancelable<'_>) -> Result<Option<ViewData>, Error> {
  // The old cache format could only record requests with a Hint.
  let (Some(cache), Some(hint)) = (&state.cache, req.hint) else {
    return Ok(None);
  };
  if req.referencing_filter.is_some()
    || req.use_archive_view == Some(true)
    || req
      .user_filter
      .as_ref()
      .is_some_and(|filter| filter.filters.iter().any(uses_v05_filter))
  {
    return Ok(None);
  }
  let keys = if req.order_by.is_some() || req.collection_filter.is_some() || req.class_filter.is_some() {
    // Match cache entries written before complete API responses were recorded.
    let query = quick_xml::se::to_string(&requests::ViewDataGetCancelable {
      session_id: "",
      use_archive_view: None,
      ..req.clone()
    })?;
    vec!["view_data_get_cancelable_with_options".to_owned(), query]
  } else {
    legacy_view_data_cache_tags(req, hint)
  };
  let tags: Vec<&str> = keys.iter().map(String::as_str).collect();
  Ok(cache.get(&tags)?)
}

fn uses_v05_filter(filter: &requests::Filter<'_>) -> bool {
  match filter {
    requests::Filter::And(filters) | requests::Filter::Or(filters) => filters.iter().any(uses_v05_filter),
    requests::Filter::Round(_) | requests::Filter::Date(_) => true,
    requests::Filter::Simple(_) | requests::Filter::CaseInsensitive(_) => false,
  }
}

fn legacy_view_data_cache_tags(req: &requests::ViewDataGetCancelable<'_>, hint: &str) -> Vec<String> {
  let mut tags = vec![
    "view_data_get_cancelable".to_owned(),
    req.class_id.to_owned(),
    req.view_short_name.to_owned(),
    hint.to_owned(),
    req.allow_timestamp_milliseconds.to_string(),
  ];

  if let Some(rows_limit) = req.rows_limit {
    tags.push(rows_limit.to_string());
  }

  if let Some(f) = req.additional_filter_bind {
    tags.push(f.clause.to_owned());
  }

  if let Some(f) = req.object_filter {
    tags.push(f.object_id.to_string());
  }

  if let Some(f) = &req.user_filter {
    if let Some(f) = f.extra_filter {
      tags.push(f.to_owned());
    }

    for filter in &f.filters {
      append_filter_tags(&mut tags, filter);
    }
  }

  tags
}

fn append_filter_tags(tags: &mut Vec<String>, filter: &requests::Filter<'_>) {
  let (column_name, operator, value) = match filter {
    requests::Filter::And(filters) | requests::Filter::Or(filters) => {
      for filter in filters {
        append_filter_tags(tags, filter);
      }
      return;
    }
    requests::Filter::Simple(filter) => (filter.column_name, filter.operator, filter.value),
    requests::Filter::CaseInsensitive(filter) => (filter.column_name, filter.operator, filter.value),
    requests::Filter::Round(_) | requests::Filter::Date(_) => return,
  };

  tags.extend([column_name.to_owned(), operator.to_owned()]);
  tags.extend(value.map(str::to_owned));
}

async fn object_class_and_archive_key_get(
  state: &AppState,
  req: owned::ObjectClassAndArchiveKeyGet,
) -> Result<ObjectClassAndArchiveKey, Error> {
  let req = req.as_borrowed();
  let object_id_tag = req.object_id.to_string();

  cached(
    state,
    &["object_class_and_archive_key_get", &object_id_tag, req.base_class_id],
    move |client| async move { client.object_class_and_archive_key_get(&req).await },
    || ObjectClassAndArchiveKey {
      class_id: None,
      archive_key: None,
    },
  )
  .await
}

async fn object_backward_references_get(
  state: &AppState,
  req: owned::ObjectBackwardReferencesGet,
) -> Result<BackwardReferences, Error> {
  let req = req.as_borrowed();
  let object_id_tag = req.object_id.to_string();
  let unfiltered_tags = ["object_backward_references_get", &object_id_tag, req.class_id];
  let reference_class_tag = req.reference_class_id.map(hex::encode);
  let tags: &[&str] = match &reference_class_tag {
    // Cache tags are joined with '+', which can appear in a class ID.
    Some(tag) => &[
      "object_backward_references_get_with_reference_class",
      &object_id_tag,
      req.class_id,
      tag,
    ],
    None => &unfiltered_tags,
  };

  cached(
    state,
    tags,
    move |client| async move {
      let body = client.object_backward_references_get(&req).await?;
      Ok(BackwardReferences { body })
    },
    || BackwardReferences { body: vec![] },
  )
  .await
}

async fn objects_lock(state: &AppState, req: owned::ObjectsLock) -> Result<LockResult, Error> {
  let req = &req.as_borrowed();
  let strings: Vec<String> = req.objects.iter().map(|o| o.id.to_string()).collect();
  let objects_tags: Vec<&str> = strings.iter().map(String::as_str).collect();
  let base_tags: Vec<&str> = vec!["objects_lock"];
  let tags = [base_tags, objects_tags].concat();

  cached(
    state,
    &tags,
    move |client| async move {
      let message = client.objects_lock(req).await?;
      Ok(LockResult { message })
    },
    || LockResult { message: None },
  )
  .await
}

async fn objects_unlock(state: &AppState, req: owned::ObjectsUnlock) -> Result<Done, Error> {
  if let Some(client) = &state.proxy {
    client
      .as2mca
      .objects_unlock(&req.session_id, req.clear_all_locks)
      .await?;
  }
  Ok(Done {})
}

async fn method_parameters_get(state: &AppState, req: owned::MethodParametersGet) -> Result<MethodParameters, Error> {
  let req = req.as_borrowed();
  let method_id_tag = req.method_id.to_string();

  cached(
    state,
    &["method_parameters_get", &method_id_tag],
    move |client| async move {
      let parameters = client.method_parameters_get(req.session_id, req.method_id).await?;
      Ok(MethodParameters { parameters })
    },
    || MethodParameters { parameters: vec![] },
  )
  .await
}

async fn method_variables_get(state: &AppState, req: owned::MethodVariablesGet) -> Result<MethodVariables, Error> {
  let req = req.as_borrowed();
  let method_id_tag = req.method_id.to_string();

  cached(
    state,
    &["method_variables_get", &method_id_tag],
    move |client| async move {
      let variables = client.method_variables_get(req.session_id, req.method_id).await?;
      Ok(MethodVariables { variables })
    },
    || MethodVariables { variables: vec![] },
  )
  .await
}

async fn method_controls_get(state: &AppState, req: owned::MethodControlsGet) -> Result<Controls, Error> {
  let req = req.as_borrowed();
  let form_id_tag = req.form_id.to_string();

  cached(
    state,
    &["method_controls_get", &form_id_tag],
    move |client| async move {
      let controls = client.method_controls_get(req.session_id, req.form_id).await?;
      Ok(Controls { controls })
    },
    || Controls { controls: vec![] },
  )
  .await
}

async fn method_client_script_get(state: &AppState, req: owned::MethodClientScriptGet) -> Result<ClientScript, Error> {
  let req = req.as_borrowed();
  let method_id_tag = req.method_id.to_string();

  cached(
    state,
    &["method_client_script_get", &method_id_tag],
    move |client| async move {
      let text = client.method_client_script_get(req.session_id, req.method_id).await?;
      Ok(ClientScript {
        text: text.unwrap_or_default(),
      })
    },
    || ClientScript { text: String::new() },
  )
  .await
}

async fn method_begin(state: &AppState, req: owned::MethodBegin) -> Result<MethodFrame, Error> {
  let req = req.as_borrowed();
  let method_id_tag = req.method_id.to_string();

  cached(
    state,
    &["method_begin", &method_id_tag],
    move |client| async move {
      let frame_id = client.method_begin(req.session_id, req.method_id).await?;
      Ok(MethodFrame {
        frame_id: Some(frame_id),
      })
    },
    || MethodFrame { frame_id: Some(0) },
  )
  .await
}

async fn method_end(state: &AppState, req: owned::MethodEnd) -> Result<MethodFrame, Error> {
  let req = req.as_borrowed();
  let frame_id_tag = req.frame_id.to_string();

  cached(
    state,
    &["method_end", &frame_id_tag],
    move |client| async move {
      let frame_id = client.method_end(req.session_id, req.frame_id).await?;
      Ok(MethodFrame { frame_id })
    },
    || MethodFrame { frame_id: None },
  )
  .await
}

async fn method_validate_default(state: &AppState, req: owned::MethodValidateDefault) -> Result<Validate, Error> {
  let req = &req.as_borrowed();
  let mut keys = vec![
    "method_validate_default".to_owned(),
    req.method_id.to_string(),
    req.info.to_owned(),
    req.do_commit.to_string(),
    req.class_id.to_owned(),
    req.debug_level.to_string(),
    req.is_called_from_another_method.to_string(),
    req.read_only.to_string(),
    req.get_debug_text.to_string(),
    req.optimized_grid_updates.to_string(),
  ];
  keys.extend(req.lock_object_class_id.map(str::to_owned));
  keys.extend(req.object_id.iter().map(ToString::to_string));
  let tags: Vec<&str> = keys.iter().map(String::as_str).collect();

  cached(
    state,
    &tags,
    move |client| async move { client.method_validate_default(req).await },
    || Validate {
      object_id: None,
      debug_text: None,
      controls_states: None,
    },
  )
  .await
}

async fn method_validate(state: &AppState, req: owned::MethodValidate) -> Result<Validate, Error> {
  let req = &req.as_borrowed();
  let mut keys = vec![
    "method_validate".to_owned(),
    req.method_id.to_string(),
    req.r#type.to_string(),
    req.info.to_owned(),
    req.do_commit.to_string(),
    req.get_debug_text.to_string(),
    req.optimized_grid_updates.to_string(),
  ];
  append_method_input_tags(&mut keys, &req.controls_states, &req.plpcall_parameters);
  let tags: Vec<&str> = keys.iter().map(String::as_str).collect();

  cached(
    state,
    &tags,
    |client| async { client.method_validate(req).await },
    || Validate {
      object_id: None,
      debug_text: None,
      controls_states: None,
    },
  )
  .await
}

async fn method_execute(state: &AppState, req: owned::MethodExecute) -> Result<MethodResult, Error> {
  let req = &req.as_borrowed();
  let mut keys = vec![
    "method_execute".to_owned(),
    req.method_id.to_string(),
    req.do_commit.to_string(),
    req.optimized_grid_updates.to_string(),
  ];
  append_method_input_tags(&mut keys, &req.controls_states, &req.plpcall_parameters);
  let tags: Vec<&str> = keys.iter().map(String::as_str).collect();

  cached(
    state,
    &tags,
    |client| async { client.method_execute(req).await },
    || MethodResult {
      value: None,
      controls_states: None,
    },
  )
  .await
}

fn append_method_input_tags(
  tags: &mut Vec<String>,
  controls: &[requests::ControlState<'_>],
  parameters: &[requests::PLPCallParameter<'_>],
) {
  for control in controls {
    tags.extend([control.id.to_string(), control.value.to_owned()]);
  }

  for parameter in parameters {
    for entity in parameter.source.iter().chain(&parameter.target) {
      match entity {
        requests::PLPEntity::PLPConstant(constant) => tags.push(constant.value.to_owned()),
        requests::PLPEntity::PLPVariable(variable) => {
          tags.extend([variable.method_id.to_string(), variable.name.to_owned()]);
        }
        requests::PLPEntity::PLPParameter(parameter) => {
          tags.extend([parameter.method_id.to_string(), parameter.name.to_owned()]);
        }
      }
    }
  }
}

async fn cached<'a, T, F, D, Fut>(state: &'a AppState, tags: &[&str], f: F, df: D) -> Result<T, Error>
where
  F: Fn(&'a Client) -> Fut,
  D: FnOnce() -> T,
  Fut: Future<Output = as2mca_api::error::Result<T>>,
  T: DeserializeOwned + Serialize + Sync,
{
  if let Some(client) = &state.proxy {
    let res = f(&client.as2mca).await?;
    if let Some(c) = &state.cache {
      c.set(tags, &res)?;
    }
    return Ok(res);
  }
  if let Some(c) = &state.cache {
    let data = c.get(tags)?.unwrap_or_else(df);
    return Ok(data);
  }
  Ok(df())
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use axum::{Router, body::to_bytes, routing::post};

  use super::*;
  use crate::infrastructure::{cache::DiskCacheManager, proxy::Proxy};

  async fn send_request(state: &AppState, xml: String) -> Response<Body> {
    api(
      State(state.clone()),
      WarPath("mock".into()),
      JSessionId("cookie-session".into()),
      Bytes::from(xml),
    )
    .await
    .unwrap()
  }

  async fn request(state: &AppState, command: &str) -> String {
    let response = send_request(state, format!("<Request>{command}</Request>")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    String::from_utf8(body.to_vec()).unwrap()
  }

  async fn start_upstream(router: Router) -> (Arc<Proxy>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let reqwest = reqwest::Client::new();
    let proxy = Proxy {
      as2mca: Client::with_client(base_url.as_str(), reqwest.clone()).unwrap(),
      reqwest,
      base_url,
      session: Session {
        session_id: "upstream".into(),
        debug_pipe_name: String::new(),
      },
    };
    (Arc::new(proxy), server)
  }

  fn view_data_request(session: &str, filter: &str) -> String {
    format!(
      r#"<ViewDataGetCancelable SessionID="{session}" ClassID="source" ViewShortName="main" Hint="FIRST_ROWS" AllowTimestampMilliseconds="true">{filter}</ViewDataGetCancelable>"#
    )
  }

  #[tokio::test]
  async fn proxy_preserves_an_api_error_without_server_error_info() {
    let error_xml = r#"<Response><Error Text="View unavailable"/></Response>"#;
    let router = Router::new().route("/api", post(move || async move { error_xml }));
    let (proxy, server) = start_upstream(router).await;
    let state = AppState::new("mock", Some(proxy), None);

    let response = api(
      State(state),
      WarPath("mock".into()),
      JSessionId("cookie-session".into()),
      Bytes::from_static(br#"<Request><ViewColumnsGet SessionID="upstream" ViewID="42"/></Request>"#),
    )
    .await
    .unwrap_err()
    .into_response();
    server.abort();

    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(body, format!("{XML_HEADER}{error_xml}"));
  }

  #[tokio::test]
  async fn referencing_filter_skips_legacy_view_data_cache() {
    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCacheManager::new(temp.path().join("cache.redb")).unwrap();
    cache
      .set_bytes(
        &["view_data_get_cancelable", "source", "main", "FIRST_ROWS", "true"],
        br#"<ViewData><Row><RowItem ColumnName="NAME" Value="legacy row"/></Row></ViewData>"#,
      )
      .unwrap();
    let state = AppState::new("mock", None, Some(cache));

    let unfiltered = request(&state, &view_data_request("session", "")).await;
    assert!(unfiltered.contains("legacy row"), "{unfiltered}");

    let filtered = request(
      &state,
      &view_data_request("session", r#"<ReferencingFilter ReferencingObjectID="42"/>"#),
    )
    .await;
    assert_eq!(filtered, format!("{XML_HEADER}<Response><ViewData/></Response>"));
  }

  #[tokio::test]
  async fn replay_ignores_session_id_but_keeps_raw_referencing_filter() {
    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCacheManager::new(temp.path().join("cache.redb")).unwrap();
    let filter = r#"<ReferencingFilter ReferencingObjectID="42"><ReferencingColumn Name="OWNER"></ReferencingColumn></ReferencingFilter>"#;
    let key = format!(
      r#"<Request><ViewDataGetCancelable ClassID="source" ViewShortName="main" Hint="FIRST_ROWS" AllowTimestampMilliseconds="true">{filter}</ViewDataGetCancelable></Request>"#
    );
    let recorded =
      r#"<Response><ViewData><Row><RowItem ColumnName="NAME" Value="recorded row"/></Row></ViewData></Response>"#;
    cache
      .set_bytes(&["api-response-v0.5", &key], recorded.as_bytes())
      .unwrap();
    let state = AppState::new("mock", None, Some(cache));

    let request_filter = filter.replace("></ReferencingColumn>", "/>");
    for session in ["first-session", "another-session"] {
      assert_eq!(
        request(&state, &view_data_request(session, &request_filter)).await,
        recorded
      );
    }
    let changed_filter = request_filter.replace("OWNER", "CREATOR");
    assert_eq!(
      request(&state, &view_data_request("another-session", &changed_filter)).await,
      format!("{XML_HEADER}<Response><ViewData/></Response>")
    );
  }

  #[tokio::test]
  async fn rejected_view_filter_is_forwarded_and_its_protocol_error_is_replayed() {
    let filter = r#"<ReferencingFilter ReferencingObjectID="not-a-number"></ReferencingFilter>"#;
    let command = view_data_request("client-session", filter);
    assert!(quick_xml::de::from_str::<Request>(&format!("<Request>{command}</Request>")).is_err());
    let protocol_error = r#"<Response><Error Message="Invalid object ID" Details="not-a-number"/></Response>"#;
    let expected_upstream = format!(
      "{XML_HEADER}<Request>{}</Request>",
      view_data_request("upstream", filter)
    );
    let router = Router::new().route(
      "/api",
      post(move |body: String| async move {
        if body == expected_upstream {
          protocol_error.to_owned()
        } else {
          format!("Unexpected upstream request: {body}")
        }
      }),
    );
    let (proxy, server) = start_upstream(router).await;
    let temp = tempfile::tempdir().unwrap();
    let cache_path = temp.path().join("cache.redb");
    let cache = DiskCacheManager::new(&cache_path).unwrap();
    let state = AppState::new("mock", Some(proxy), Some(cache));
    assert_eq!(request(&state, &command).await, protocol_error);
    server.abort();
    drop(state);

    let cache = DiskCacheManager::new(cache_path).unwrap();
    let state = AppState::new("mock", None, Some(cache));
    let replay_command = view_data_request("another-session", filter);
    assert_eq!(request(&state, &replay_command).await, protocol_error);

    for xml in [
      format!("<Request>{replay_command}"),
      format!("<Request>{replay_command}</Request><"),
      format!("<Request>{}</Request>", replay_command.replace("not-a-number", "other")),
    ] {
      assert_eq!(send_request(&state, xml).await.status(), StatusCode::NOT_IMPLEMENTED);
    }
  }

  #[tokio::test]
  async fn backward_reference_filter_is_forwarded_and_cached_separately() {
    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCacheManager::new(temp.path().join("cache.redb")).unwrap();
    cache
      .set_bytes(
        &["object_backward_references_get", "42", "target"],
        br#"<BackwardReferences><BackwardReference ClassID="legacy"/></BackwardReferences>"#,
      )
      .unwrap();
    let upstream = Router::new().route(
      "/api",
      post(|body: String| async move {
        if body.contains(r#"ReferenceClassID="source""#) {
          r#"<Response><BackwardReferences><BackwardReference ClassID="source"/></BackwardReferences></Response>"#
        } else {
          "<Response><BackwardReferences/></Response>"
        }
      }),
    );
    let (proxy, server) = start_upstream(upstream).await;
    let mut state = AppState::new("mock", Some(proxy), Some(cache));
    let filtered =
      r#"<ObjectBackwardReferencesGet SessionID="session" ObjectID="42" ClassID="target" ReferenceClassID="source"/>"#;
    let response = request(&state, filtered).await;
    server.abort();
    assert!(
      response.contains(r#"<BackwardReference ClassID="source""#),
      "{response}"
    );

    state.proxy = None;
    assert_eq!(request(&state, filtered).await, response);
    let unfiltered = request(
      &state,
      r#"<ObjectBackwardReferencesGet SessionID="another-session" ObjectID="42" ClassID="target"/>"#,
    )
    .await;
    assert!(
      unfiltered.contains(r#"<BackwardReference ClassID="legacy""#),
      "{unfiltered}"
    );
    let other_filter = filtered.replace("source", "other");
    assert!(!request(&state, &other_filter).await.contains("<BackwardReference "));
  }
}
