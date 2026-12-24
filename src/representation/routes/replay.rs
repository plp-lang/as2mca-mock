use as2mca_api::requests::XML_HEADER;
use axum::{
  body::Body,
  http::{Response, StatusCode, header::CONTENT_TYPE},
  response::IntoResponse,
};
use quick_xml::{
  DeError, Reader, Writer,
  events::{BytesEnd, BytesStart, Event},
};
use serde::Deserialize;

use crate::{
  error::{Error, new_error},
  representation::app::AppState,
};

// The library exposes the LOB structs but does not include them in its RequestBody.
#[derive(Deserialize)]
pub(super) enum LobRequest {
  Request {
    #[serde(rename = "$value")]
    command: LobCommand,
  },
}

#[derive(Deserialize)]
pub(super) enum LobCommand {
  #[serde(rename = "CLOBLoad")]
  Clob(as2mca_api::requests::owned::CLOBLoad),
  #[serde(rename = "BLOBLoad")]
  Blob(as2mca_api::requests::owned::BLOBLoad),
  #[serde(other)]
  Other,
}

pub(super) fn lob_request(xml: &str) -> Result<LobRequest, Error> {
  // Validate the LOB parameters without interpreting any command after it.
  Ok(quick_xml::de::from_reader(
    first_command(xml, SessionId::Preserve)?.as_slice(),
  )?)
}

pub(super) fn is_view_query(xml: &str) -> bool {
  // A typed filter can fail to deserialize even when the XML is well formed.
  // Check the whole envelope before reusing the first command's cache entry.
  let mut reader = Reader::from_str(xml);
  reader.config_mut().expand_empty_elements = true;
  reader.config_mut().check_comments = true;
  reader.config_mut().trim_text(true);
  let mut depth = 0;
  let mut has_query = false;
  while let Ok(event) = reader.read_event() {
    match event {
      Event::Start(element) => {
        if depth == 0 && (has_query || element.name().as_ref() != "Request") {
          return false;
        }
        if depth == 1 && !has_query {
          has_query = matches!(
            element.name().as_ref(),
            "ViewDataGet"
              | "ViewDataGetCancelable"
              | "ViewDataCountGet"
              | "ViewDataCountGetCancelable"
              | "ViewDataStatisticsOnColumnGet"
              | "ViewDataStatisticsOnColumnGetCancelable"
              | "ViewDataSumColumnsGet"
              | "ViewDataSumColumnsGetCancelable"
          );
          if !has_query {
            return false;
          }
        }
        if element.attributes().any(|attribute| attribute.is_err()) {
          return false;
        }
        depth += 1;
      }
      Event::End(_) => {
        depth -= 1;
        if depth == 0 && !has_query {
          return false;
        }
      }
      Event::Eof => return depth == 0 && has_query,
      Event::Comment(_) | Event::PI(_) => {}
      Event::Decl(_) | Event::DocType(_) if depth == 0 && !has_query => {}
      Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) if depth >= 2 => {}
      _ => return false,
    }
  }
  false
}

pub(super) async fn exchange(state: &AppState, request_xml: &str) -> Result<Option<Response<Body>>, Error> {
  let key = first_command(request_xml, SessionId::Remove)?;
  let tags = ["api-response-v0.5", std::str::from_utf8(&key)?];
  if let Some(proxy) = &state.proxy {
    let url = proxy.base_url.join("api")?;
    let request = first_command(request_xml, SessionId::Replace(&proxy.session.session_id))?;
    let mut body = Vec::with_capacity(XML_HEADER.len() + request.len());
    body.extend_from_slice(XML_HEADER.as_bytes());
    body.extend_from_slice(&request);
    let upstream = proxy.reqwest.post(url).body(body).send().await?;
    let status = upstream.status();
    let response = upstream.bytes().await?;
    // Record protocol responses (including XML errors), leaving the last recording
    // intact when an HTTP or transport error prevents a successful exchange.
    if status == StatusCode::OK
      && let Some(cache) = &state.cache
    {
      cache.set_bytes(&tags, &response)?;
    }
    return Ok(Some(xml_response(status, response)));
  }

  if let Some(cache) = &state.cache
    && let Some(response) = cache.get_bytes(&tags)?
  {
    return Ok(Some(xml_response(StatusCode::OK, response)));
  }
  Ok(None)
}

#[derive(Clone, Copy)]
enum SessionId<'a> {
  Preserve,
  Remove,
  Replace(&'a str),
}

fn first_command(xml: &str, session_id: SessionId<'_>) -> Result<Vec<u8>, DeError> {
  // The Rust request models do not cover every protocol filter. Keep the source XML
  // for forwarding and recording so unmodeled filters remain part of the request.
  let mut reader = Reader::from_str(xml);
  reader.config_mut().expand_empty_elements = true;
  let mut writer = Writer::new(Vec::new());
  let mut depth = 0;
  let mut is_sum = false;
  loop {
    let event = match reader.read_event()? {
      Event::Start(element) => {
        if depth == 0 && element.name().as_ref() != "Request" {
          return Err(DeError::Custom("expected Request envelope".into()));
        }
        let name = element.name();
        if depth == 1 {
          is_sum = matches!(
            name.as_ref(),
            "ViewDataSumColumnsGet" | "ViewDataSumColumnsGetCancelable"
          );
        }
        let rewrite = depth == 1 || (depth == 2 && is_sum && name.as_ref() == "Filter");
        depth += 1;
        Event::Start(if rewrite {
          rewrite_session(element, session_id)?
        } else {
          element
        })
      }
      Event::End(element) => {
        if depth <= 1 {
          return Err(DeError::Custom("expected a command inside Request".into()));
        }
        depth -= 1;
        writer
          .write_event(Event::End(element))
          .map_err(quick_xml::Error::from)?;
        if depth == 1 {
          writer
            .write_event(Event::End(BytesEnd::new("Request")))
            .map_err(quick_xml::Error::from)?;
          return Ok(writer.into_inner());
        }
        continue;
      }
      Event::Eof => return Err(DeError::UnexpectedEof),
      _ if depth <= 1 => continue,
      event => event,
    };
    writer.write_event(event).map_err(quick_xml::Error::from)?;
  }
}

fn rewrite_session(element: BytesStart<'_>, session_id: SessionId<'_>) -> Result<BytesStart<'static>, DeError> {
  if matches!(session_id, SessionId::Preserve) {
    return Ok(element.into_owned());
  }
  let mut rewritten = element.to_owned();
  rewritten.clear_attributes();
  for attribute in element.attributes() {
    let attribute = attribute?;
    if attribute.key.as_ref() != "SessionID" {
      rewritten.push_attribute(attribute);
    } else if let SessionId::Replace(value) = session_id {
      rewritten.push_attribute(("SessionID", value));
    }
  }
  Ok(rewritten.into_owned())
}

pub(super) fn empty_response(body: &str) -> Response<Body> {
  xml_response(StatusCode::OK, format!("{XML_HEADER}<Response>{body}</Response>"))
}

pub(super) fn missing_job() -> Result<Response<Body>, Error> {
  Ok(
    new_error(
      "Cache entry not found".into(),
      "No recorded response for this view job".into(),
    )?
    .into_response(),
  )
}

fn xml_response(status: StatusCode, body: impl Into<Body>) -> Response<Body> {
  (status, [(CONTENT_TYPE, "text/xml; charset=utf-8")], body.into()).into_response()
}
