use std::future;

use crate::error::Error;
use axum::{
  extract::FromRequestParts,
  http::{header::COOKIE, request::Parts},
};
use fake::rand;

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct JSessionId(pub String);

impl<S> FromRequestParts<S> for JSessionId
where
  S: Send + Sync,
{
  type Rejection = Error;

  fn from_request_parts(parts: &mut Parts, _state: &S) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
    if let Some(cookie_header) = parts.headers.get(COOKIE)
      && let Ok(cookie) = cookie_header.to_str()
    {
      for cookie_part in cookie.split(';') {
        let cookie_part = cookie_part.trim();
        if let Some((name, value)) = cookie_part.split_once('=')
          && name.trim() == "JSESSIONID"
        {
          return future::ready(Ok(Self(value.trim().to_string())));
        }
      }
    }
    // Генерируем 16 случайных байт, для id сессии
    // 1 байт = 2 hex-символа, значит 16 байт = 32 hex-символа.
    let session_id = hex::encode(rand::random::<[u8; 16]>()).to_uppercase();
    future::ready(Ok(Self(session_id)))
  }
}
