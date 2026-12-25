use std::{collections::VecDeque, sync::Mutex};

use as2mca_api::{
  requests::{CollectionFilter, owned::RequestBody},
  responses::{
    Count, CountCancelable, Done, ResponseBody, Row, StatisticsOnColumn, StatisticsOnColumnCancelable, ViewData,
  },
};
use serde::Serialize;

use crate::demo::{
  Catalog,
  query::{self, Filters, Query, QueryResult},
};

mod wire;
pub(in crate::representation::routes) use wire::validate;

#[derive(Serialize)]
#[serde(rename = "Response")]
pub(in crate::representation::routes) struct SyncResponse {
  #[serde(rename = "$value")]
  body: SyncBody,
}

#[derive(Serialize)]
enum SyncBody {
  Rows(ViewData),
  StatisticsOnColumn(StatisticsOnColumn),
}

pub(in crate::representation::routes) enum Reply {
  Typed(ResponseBody),
  Synchronous(SyncResponse),
}

impl From<ResponseBody> for Reply {
  fn from(body: ResponseBody) -> Self {
    Self::Typed(body)
  }
}

const JOB_LIMIT: usize = 64;

#[derive(Default)]
pub struct Jobs(Mutex<JobQueue>);

#[derive(Default)]
struct JobQueue {
  last_id: i32,
  entries: VecDeque<(i32, String, JobResult)>,
}

#[derive(Clone)]
enum JobResult {
  Rows(Vec<Row>),
  Count(Option<i64>),
  Statistics(StatisticsOnColumn),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
  Rows,
  Count,
  Statistics,
}

impl JobResult {
  const fn kind(&self) -> Kind {
    match self {
      Self::Rows(_) => Kind::Rows,
      Self::Count(_) => Kind::Count,
      Self::Statistics(_) => Kind::Statistics,
    }
  }

  const fn is_empty(&self) -> bool {
    match self {
      Self::Rows(rows) => rows.is_empty(),
      Self::Count(count) => matches!(count, None | Some(0)),
      Self::Statistics(stats) => stats.minimum.is_none(),
    }
  }

  fn complete(self) -> ResponseBody {
    match self {
      Self::Rows(rows) => ResponseBody::ViewData(rows_body(rows)),
      Self::Count(value) => ResponseBody::CountCancelable(CountCancelable {
        value,
        job: None,
        next_ping_timeout: None,
      }),
      Self::Statistics(stats) => ResponseBody::StatisticsOnColumnCancelable(StatisticsOnColumnCancelable {
        average: stats.average,
        minimum: stats.minimum,
        maximum: stats.maximum,
        sum: stats.sum,
        count: stats.count,
        job: None,
        next_ping_timeout: None,
      }),
    }
  }
}

impl Kind {
  const fn pending(self, job: i32) -> ResponseBody {
    match self {
      Self::Rows => ResponseBody::ViewData(ViewData {
        job: Some(job),
        next_ping_timeout: Some(0),
        row: Vec::new(),
      }),
      Self::Count => ResponseBody::CountCancelable(CountCancelable {
        job: Some(job),
        next_ping_timeout: Some(0),
        value: None,
      }),
      Self::Statistics => ResponseBody::StatisticsOnColumnCancelable(StatisticsOnColumnCancelable {
        job: Some(job),
        next_ping_timeout: Some(0),
        average: None,
        minimum: None,
        maximum: None,
        sum: None,
        count: None,
      }),
    }
  }
}

impl Jobs {
  fn start(&self, session: Option<&str>, result: JobResult) -> QueryResult<ResponseBody> {
    // Empty results and session-less requests do not need retained jobs.
    let Some(session) = session.filter(|session| !session.is_empty() && !result.is_empty()) else {
      return Ok(result.complete());
    };
    let pending_kind = result.kind();
    let mut queue = self.0.lock().map_err(|_| "view job queue is unavailable")?;
    let id = queue.last_id.checked_add(1).ok_or("view job IDs exhausted")?;
    queue.last_id = id;
    if queue.entries.len() == JOB_LIMIT {
      queue.entries.pop_front();
    }
    queue.entries.push_back((id, session.to_owned(), result));
    drop(queue);
    Ok(pending_kind.pending(id))
  }

  fn ping(&self, session: Option<&str>, id: i32, kind: Kind) -> QueryResult<ResponseBody> {
    let queue = self.0.lock().map_err(|_| "view job queue is unavailable")?;
    queue
      .entries
      .iter()
      .find(|(job, owner, result)| *job == id && Some(owner.as_str()) == session && result.kind() == kind)
      .map(|(_, _, result)| result.clone().complete())
      .ok_or_else(|| missing_job(id))
  }

  fn delete(&self, session: Option<&str>, id: i32) -> QueryResult<ResponseBody> {
    let mut queue = self.0.lock().map_err(|_| "view job queue is unavailable")?;
    let index = queue
      .entries
      .iter()
      .position(|(job, owner, _)| *job == id && Some(owner.as_str()) == session)
      .ok_or_else(|| missing_job(id))?;
    queue.entries.remove(index);
    drop(queue);
    Ok(ResponseBody::Done(Done {}))
  }

  pub(in crate::representation::routes) fn disconnect(&self, session: &str) {
    if let Ok(mut queue) = self.0.lock() {
      queue.entries.retain(|(_, owner, _)| owner != session);
    }
  }
}

fn missing_job(id: i32) -> String {
  format!("unknown view job: {id}")
}

macro_rules! filters {
  ($request:expr) => {
    Filters {
      object_filter: $request.object_filter,
      collection_filter: $request.collection_filter.as_ref().map(|filter| CollectionFilter {
        collection_id: &filter.collection_id,
      }),
      class_filter: $request.class_filter.as_ref(),
      user_filter: $request.user_filter.as_ref(),
      referencing_filter: $request.referencing_filter.as_ref(),
      additional_filter_bind: $request.additional_filter_bind.is_some(),
    }
  };
}

macro_rules! query {
  ($catalog:expr, $req:ident) => {
    Query::new(
      $catalog,
      Some(&$req.class_id),
      Some(&$req.view_short_name),
      $req.use_archive_view,
      filters!($req),
    )
  };
  ($catalog:expr, $req:ident, $filters:expr) => {
    Query::new(
      $catalog,
      $req.class_id.as_deref(),
      $req.view_short_name.as_deref(),
      $req.use_archive_view,
      $filters,
    )
  };
}

macro_rules! rows {
  ($catalog:expr, $req:ident) => {
    query!($catalog, $req)?.render($req.order_by.as_deref(), $req.rows_limit, $req.hint.as_deref())
  };
}

macro_rules! statistics {
  ($catalog:expr, $req:ident) => {
    query::statistics(
      query!($catalog, $req, filters!($req))?,
      $req.column_name.as_deref(),
      $req.precision.as_deref(),
    )
  };
}

macro_rules! sums {
  ($catalog:expr, $req:ident) => {
    query::sums(
      &query!(
        $catalog,
        $req,
        $req.filter.as_ref().map(|filter| filters!(filter)).unwrap_or_default()
      )?,
      $req.sum_columns.as_ref(),
      $req.group_columns.as_ref(),
      $req.group_by.as_deref(),
    )
  };
}

pub(in crate::representation::routes) fn run(
  catalog: &Catalog,
  jobs: &Jobs,
  request: &RequestBody,
) -> QueryResult<Reply> {
  let response = match request {
    RequestBody::ViewDataGet(req) => return Ok(sync_rows(rows!(catalog, req)?)),
    RequestBody::ViewDataGetCancelable(req) => {
      jobs.start(Some(&req.session_id), JobResult::Rows(rows!(catalog, req)?))?
    }
    RequestBody::ViewDataCountGet(req) => ResponseBody::Count(Count {
      value: query!(catalog, req)?.count()?,
    }),
    RequestBody::ViewDataCountGetCancelable(req) => {
      jobs.start(Some(&req.session_id), JobResult::Count(query!(catalog, req)?.count()?))?
    }
    RequestBody::ViewDataStatisticsOnColumnGet(req) => {
      return Ok(Reply::Synchronous(SyncResponse {
        body: SyncBody::StatisticsOnColumn(statistics!(catalog, req)?),
      }));
    }
    RequestBody::ViewDataStatisticsOnColumnGetCancelable(req) => jobs.start(
      req.session_id.as_deref(),
      JobResult::Statistics(statistics!(catalog, req)?),
    )?,
    RequestBody::ViewDataSumColumnsGet(req) => {
      sum_session(req.session_id.as_deref(), req.filter.as_ref())?;
      return Ok(sync_rows(sums!(catalog, req)?));
    }
    RequestBody::ViewDataSumColumnsGetCancelable(req) => {
      let session = sum_session(req.session_id.as_deref(), req.filter.as_ref())?;
      jobs.start(session, JobResult::Rows(sums!(catalog, req)?))?
    }
    RequestBody::ViewDataJobPing(req) => jobs.ping(req.session_id.as_deref(), req.job, Kind::Rows)?,
    RequestBody::ViewDataCountJobPing(req) => jobs.ping(req.session_id.as_deref(), req.job, Kind::Count)?,
    RequestBody::ViewDataStatisticsOnColumnJobPing(req) => {
      jobs.ping(req.session_id.as_deref(), req.job, Kind::Statistics)?
    }
    RequestBody::ViewDataJobDelete(req) => jobs.delete(req.session_id.as_deref(), req.job)?,
    _ => return Err("unsupported view command".into()),
  };
  Ok(response.into())
}

fn sum_session<'a>(
  session: Option<&'a str>,
  filter: Option<&'a as2mca_api::requests::owned::ViewDataFilter>,
) -> QueryResult<Option<&'a str>> {
  let nested_session = filter.and_then(|filter| filter.session_id.as_deref());
  if let (Some(outer), Some(inner)) = (session, nested_session)
    && outer != inner
  {
    return Err("sum Filter SessionID differs from the request SessionID".into());
  }
  Ok(session.or(nested_session))
}

const fn rows_body(rows: Vec<Row>) -> ViewData {
  ViewData {
    job: None,
    next_ping_timeout: None,
    row: rows,
  }
}

const fn sync_rows(rows: Vec<Row>) -> Reply {
  Reply::Synchronous(SyncResponse {
    body: SyncBody::Rows(rows_body(rows)),
  })
}
