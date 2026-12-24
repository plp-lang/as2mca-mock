use clap::Parser;
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use shadow_rs::shadow;

shadow!(build);

#[derive(Clone, Debug, ValueEnum, Serialize, Deserialize)]
pub enum LogFormat {
  Pretty,
  Compact,
  Json,
}

#[derive(Parser, Clone, Debug, Serialize, Deserialize)]
#[command(author, version, long_about = None)]
pub struct Args {
  /// Режим работы сервера:
  /// - mock: использовать встроенный демонстрационный каталог
  /// - cache: использовать кэш из диска для выдачи результатов на запросы
  /// - proxy: перенаправлять запрос на СП
  /// - cache+proxy: перенаправлять запрос на СП и кешировать ответы на диск
  #[arg(long, env = "AS2MCA_MOCK_MODE", default_value = "mock")]
  pub mode: String,

  /// URL сервера приложений
  #[arg(long, env = "AS2MCA_MOCK_URL")]
  pub url: Option<String>,

  /// Логин от пользователя сервера приложений
  #[arg(long, env = "AS2MCA_MOCK_USERNAME")]
  pub username: Option<Box<str>>,

  /// Пароль от пользователя сервера приложений
  #[arg(long, env = "AS2MCA_MOCK_PASSWORD")]
  pub password: Option<Box<str>>,

  /// Пароль от пользователя сервера приложений
  #[arg(long, env = "AS2MCA_MOCK_CACHE_PATH")]
  pub cache_path: Option<Box<str>>,

  /// Наименование приложения, префикс для всех HTTP запросов. Повторяет поведение TOMCAT.
  #[arg(short, long, env = "AS2MCA_MOCK_WEB_APP_NAME", default_value = "platform2mca")]
  pub web_app_name: Box<str>,

  /// Хост сервера
  #[arg(long, env = "AS2MCA_MOCK_HOST", default_value = "0.0.0.0")]
  pub host: Box<str>,

  /// Порт сервера
  #[arg(short, long, env = "AS2MCA_MOCK_PORT", default_value_t = 3000)]
  pub port: u16,

  /// Формат логирования
  #[arg(long, env = "AS2MCA_MOCK_LOG_FORMAT", default_value = "compact")]
  pub log_format: LogFormat,

  /// Уровень логирования
  #[arg(long, env = "AS2MCA_MOCK_LOG_FILTER")]
  pub log_filter: Option<String>,

  /// Для совместимости с `RUST_LOG`
  #[arg(env = "RUST_LOG", default_value = "info")]
  pub rust_log: String,

  /// Список разрешенных url для CORS
  #[arg(
    long,
    env = "AS2MCA_MOCK_CORS_ALLOWED_ORIGINS",
    default_value = "http://localhost:8000",
    value_delimiter = ','
  )]
  pub cors_allowed_origins: Vec<String>,
}

/// # Errors
pub fn validate_args(args: &Args) -> Result<(bool, bool), String> {
  let (is_proxy, is_cache) = match args.mode.as_str() {
    "" | "mock" => (false, false),
    "proxy" => (true, false),
    "cache" => (false, true),
    "cache+proxy" | "proxy+cache" => (true, true),
    mode => {
      return Err(format!(
        "Unknown mode {mode:?}; expected mock, cache, proxy, cache+proxy or proxy+cache"
      ));
    }
  };

  if is_proxy {
    if args.url.is_none() {
      return Err("Proxy mode requires --url (`AS2MCA_MOCK_URL`) to be set".into());
    }
    if args.username.is_none() {
      return Err("Proxy mode requires --username (`AS2MCA_MOCK_USERNAME`) to be set".into());
    }
    if args.password.is_none() {
      return Err("Proxy mode requires --password (`AS2MCA_MOCK_PASSWORD`) to be set".into());
    }
  }

  if is_cache {
    if args.cache_path.is_none() {
      return Err("Cache mode requires --cache-path (`AS2MCA_MOCK_CACHE_PATH`) to be set".into());
    }
    if let Some(path) = &args.cache_path
      && path.is_empty()
    {
      return Err("Cache path cannot be empty".into());
    }
  }

  Ok((is_proxy, is_cache))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn default_mode_is_mock() {
    use clap::{CommandFactory, FromArgMatches};

    let matches = Args::command()
      .mut_arg("mode", |arg| arg.env(None))
      .get_matches_from(["as2mca-mock"]);
    let args = Args::from_arg_matches(&matches).unwrap();
    assert_eq!(args.mode, "mock");
    assert_eq!(validate_args(&args), Ok((false, false)));
  }

  #[test]
  fn mock_needs_no_backend_and_only_exact_backend_modes_are_accepted() {
    for (mode, expected) in [
      ("", Ok((false, false))),
      ("mock", Ok((false, false))),
      ("cache", Ok((false, true))),
      ("proxy", Ok((true, false))),
      ("cache+proxy", Ok((true, true))),
      ("proxy+cache", Ok((true, true))),
      ("proxxy", Err(())),
      ("cached", Err(())),
      ("proxy-cache", Err(())),
      ("cache+proxy+mock", Err(())),
    ] {
      let mut args = Args::parse_from(["as2mca-mock", "--mode", mode]);
      let (use_proxy, use_cache) = expected.unwrap_or_default();
      args.url = use_proxy.then(|| "http://127.0.0.1:3000/".into());
      args.username = use_proxy.then(|| "demo".into());
      args.password = use_proxy.then(|| "demo".into());
      args.cache_path = use_cache.then(|| "demo.redb".into());
      assert_eq!(validate_args(&args).map_err(|_| ()), expected, "{mode:?}");
    }
  }
}
