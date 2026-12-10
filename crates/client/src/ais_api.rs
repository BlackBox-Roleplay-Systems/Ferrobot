//! The client's AIS v3 calls (see [`crate::ais`]): one request sent as `llaisapi.cpp` sends it,
//! the viewer's background fetch of a whole inventory (`LLInventoryModelBackgroundFetch`'s AIS
//! path), and the two-stage `InventoryThumbnailUpload` (`post_thumbnail_image_coro`).
//!
//! Capability URLs are secrets of the session: they are never logged, and network errors drop them.

use crate::ais::{self, Api, Model, Request as AisRequest};
use crate::{Client, ClientError, Request};
use ferro_llsd::{Llsd, from_xml, to_xml};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// `HTTP_TIMEOUT` of llaisapi.cpp.
const AIS_TIMEOUT: Duration = Duration::from_secs(180);
/// A folder asked for more often than this in one background fetch is the "fetched over and over"
/// signature of a reply the viewer cannot version (AIS-V3-SPEC §1c-bis).
pub const REFETCH_LIMIT: u32 = 3;
/// A bound on one background fetch.
const FETCH_REQUEST_LIMIT: usize = 5000;

/// An AIS reply as it came: the status, the body read as LLSD XML whatever its type (as
/// `responseToLLSD` does), the raw bytes for a log line.
#[derive(Debug, Clone)]
pub struct AisReply {
    pub status: u16,
    pub body: Llsd,
    pub raw: Vec<u8>,
    pub retry_after: Option<String>,
    pub elapsed: Duration,
}

impl AisReply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The start of the body, for a log line or a report.
    pub fn snippet(&self, max: usize) -> String {
        crate::caps::body_snippet(&self.raw, max)
    }
}

/// What a thumbnail upload's two stages answered.
#[derive(Debug, Clone, Default)]
pub struct ThumbnailUpload {
    pub first_status: u16,
    pub upload_status: Option<u16>,
    pub state: String,
    pub new_asset: Option<Uuid>,
    pub note: String,
    pub attempts: u32,
}

/// What a thumbnail is for (`LLFloaterSimpleSnapshot::uploadImageUploadFile`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbnailTarget {
    Item(Uuid),
    Category(Uuid),
    /// An item in an object's inventory.
    Task {
        task: Uuid,
        item: Uuid,
    },
}

/// How a background fetch went.
#[derive(Debug, Clone, Default)]
pub struct FetchReport {
    pub requests: usize,
    pub failures: Vec<String>,
    /// Requests per folder.
    pub per_folder: HashMap<Uuid, u32>,
    /// Folders asked for more than [`REFETCH_LIMIT`] times.
    pub repeated: Vec<(Uuid, u32)>,
    /// Folders the walk saw that still have no version at the end.
    pub unversioned: Vec<Uuid>,
    pub elapsed: Duration,
    /// The walk stopped at its request bound.
    pub truncated: bool,
}

/// `LLInventoryModelBackgroundFetch::EFetchType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FetchType {
    Recursive,
    FolderAndContent,
    ContentRecursive,
}

impl Client {
    /// A capability's URL in the region the bot is in.
    pub(crate) async fn capability(
        &self,
        name: &'static str,
    ) -> Result<Option<String>, ClientError> {
        self.ask_within(Duration::from_secs(10), |reply| Request::Capability {
            name,
            reply,
        })
        .await
    }

    /// The region advertises `InventoryAPIv3`: the viewer's `AISAPI::isAvailable`.
    pub async fn ais_available(&self) -> Result<bool, ClientError> {
        Ok(self.capability(ais::CAP_INVENTORY).await?.is_some())
    }

    /// Whether the region gives this capability (its URL stays inside the client).
    pub async fn has_capability(&self, name: &'static str) -> Result<bool, ClientError> {
        Ok(self.capability(name).await?.is_some())
    }

    /// Send one AIS request as the viewer does: the capability's URL with the path appended,
    /// `Content-Type` and `Accept` both `application/llsd+xml`, an LLSD XML body. Any status is an
    /// answer; only a missing capability or a network failure is an error.
    pub async fn ais_send(&self, req: &AisRequest) -> Result<AisReply, ClientError> {
        let cap = self
            .capability(req.api.cap())
            .await?
            .ok_or_else(|| ClientError::Refused(format!("no {} capability", req.api.cap())))?;
        let url = format!("{cap}{}", req.path);
        let method = reqwest::Method::from_bytes(req.method.as_bytes())
            .map_err(|_| ClientError::Refused(format!("bad method {}", req.method)))?;
        let mut b = self
            .http
            .request(method, &url)
            .header("Content-Type", "application/llsd+xml")
            .header("Accept", "application/llsd+xml")
            .timeout(AIS_TIMEOUT);
        if let Some(dest) = req.destination {
            b = b.header("Destination", dest.to_string());
        }
        if let Some(body) = &req.body {
            b = b.body(to_xml(body));
        }
        let t = Instant::now();
        let resp = b
            .send()
            .await
            .map_err(|e| ClientError::Refused(format!("AIS: {}", e.without_url())))?;
        let status = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get("Retry-After")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let raw = resp
            .bytes()
            .await
            .map_err(|e| ClientError::Refused(format!("AIS: {}", e.without_url())))?
            .to_vec();
        let body = from_xml(&raw).unwrap_or(Llsd::Undef);
        log::debug!(
            "AIS {} {:?} -> {status} ({} bytes)",
            req.method,
            req.command,
            raw.len()
        );
        Ok(AisReply {
            status,
            body,
            raw,
            retry_after,
            elapsed: t.elapsed(),
        })
    }

    /// Send a request and apply its reply to `model`, as `AISUpdate` does after every reply.
    pub async fn ais_apply(
        &self,
        model: &mut Model,
        req: &AisRequest,
    ) -> Result<(AisReply, ais::Applied), ClientError> {
        let reply = self.ais_send(req).await?;
        let applied = model.apply(req.command, req.depth, &reply.body);
        Ok((reply, applied))
    }

    /// The viewer's background fetch of a whole inventory over AIS, from an empty cache: the
    /// root asked for as "folder and content", then the subfolders in subsets of
    /// `BatchSizeAIS3`, recursively, each folder walked again until every one has a version
    /// (`LLInventoryModelBackgroundFetch::bulkFetchViaAis`, `onAISFolderCalback`,
    /// `onAISContentCalback`). The library root follows, recursively. The viewer starts from the
    /// login skeleton; this walk starts from the roots alone, which it puts in the model unversioned.
    pub async fn ais_background_fetch(
        &self,
        model: &mut Model,
        root: Uuid,
        library_root: Option<Uuid>,
    ) -> FetchReport {
        let t = Instant::now();
        let mut report = FetchReport::default();
        let mut queue: VecDeque<(Uuid, FetchType, Api)> = VecDeque::new();
        model
            .categories
            .entry(root)
            .or_insert_with(|| ais::Category {
                id: root,
                kind: ais::folder::ROOT,
                ..ais::Category::default()
            });
        queue.push_front((root, FetchType::FolderAndContent, Api::Inventory));
        if let Some(lib) = library_root.filter(|l| !l.is_nil()) {
            model
                .categories
                .entry(lib)
                .or_insert_with(|| ais::Category {
                    id: lib,
                    kind: ais::folder::ROOT,
                    ..ais::Category::default()
                });
            queue.push_back((lib, FetchType::Recursive, Api::Library));
        }
        while let Some((cat_id, kind, api)) = queue.pop_front() {
            if report.requests >= FETCH_REQUEST_LIMIT {
                report.truncated = true;
                break;
            }
            let Some(cat) = model.categories.get(&cat_id).cloned() else {
                continue;
            };
            if kind == FetchType::ContentRecursive {
                let mut children = Vec::new();
                let mut content_done = true;
                for c in model.subfolders(cat_id) {
                    // marketplace listings are fetched when needed
                    if c.version != ais::VERSION_UNKNOWN || c.kind == 53 {
                        continue;
                    }
                    if report.per_folder.get(&c.id).copied().unwrap_or(0) > REFETCH_LIMIT {
                        continue;
                    }
                    children.push(c.id);
                    if children.len() >= ais::BATCH_SIZE_AIS3 {
                        content_done = false;
                        break;
                    }
                }
                if content_done {
                    for c in model.subfolders(cat_id) {
                        if c.version != ais::VERSION_UNKNOWN {
                            queue.push_back((c.id, FetchType::Recursive, api));
                        }
                    }
                } else {
                    queue.push_back((cat_id, FetchType::ContentRecursive, api));
                }
                if children.is_empty() {
                    continue;
                }
                for c in &children {
                    *report.per_folder.entry(*c).or_default() += 1;
                }
                let req = ais::fetch_subset(cat_id, &children, api, true, 0);
                report.requests += 1;
                let ok = match self.ais_apply(model, &req).await {
                    Ok((reply, _)) if reply.ok() => true,
                    Ok((reply, _)) => {
                        report.failures.push(format!(
                            "subset of {} under {cat_id}: {}",
                            children.len(),
                            reply.status
                        ));
                        false
                    }
                    Err(e) => {
                        report.failures.push(format!("subset under {cat_id}: {e}"));
                        false
                    }
                };
                for c in children {
                    if ok {
                        for sub in model.subfolders(c) {
                            queue.push_back((sub.id, FetchType::Recursive, api));
                        }
                    } else {
                        queue.push_back((c, FetchType::Recursive, api));
                    }
                }
            } else if cat.version == ais::VERSION_UNKNOWN {
                let n = report.per_folder.entry(cat_id).or_default();
                *n += 1;
                if *n > REFETCH_LIMIT + 1 {
                    continue;
                }
                let req =
                    ais::fetch_children(&cat_id.to_string(), api, kind == FetchType::Recursive, 0);
                report.requests += 1;
                let answered = match self.ais_apply(model, &req).await {
                    Ok((reply, applied)) if reply.ok() => {
                        applied.callback_ids.first().is_some_and(|i| !i.is_nil())
                    }
                    Ok((reply, _)) => {
                        report
                            .failures
                            .push(format!("children of {cat_id}: {}", reply.status));
                        false
                    }
                    Err(e) => {
                        report.failures.push(format!("children of {cat_id}: {e}"));
                        false
                    }
                };
                match (answered, kind) {
                    (false, FetchType::Recursive) => {
                        queue.push_back((cat_id, FetchType::FolderAndContent, api));
                    }
                    (false, _) => {
                        queue.push_back((cat_id, FetchType::ContentRecursive, api));
                        if let Some(c) = model.categories.get_mut(&cat_id)
                            && c.version == ais::VERSION_UNKNOWN
                        {
                            c.version = 0;
                        }
                    }
                    (true, FetchType::Recursive) => {
                        for sub in model.subfolders(cat_id) {
                            queue.push_back((sub.id, FetchType::Recursive, api));
                        }
                    }
                    (true, _) => queue.push_front((cat_id, FetchType::ContentRecursive, api)),
                }
            } else if kind == FetchType::Recursive || kind == FetchType::FolderAndContent {
                for sub in model.subfolders(cat_id) {
                    queue.push_back((sub.id, FetchType::Recursive, api));
                }
            }
        }
        report.repeated = report
            .per_folder
            .iter()
            .filter(|(_, n)| **n > REFETCH_LIMIT)
            .map(|(id, n)| (*id, *n))
            .collect();
        report.unversioned = model
            .categories
            .values()
            .filter(|c| c.version == ais::VERSION_UNKNOWN)
            .map(|c| c.id)
            .collect();
        report.elapsed = t.elapsed();
        report
    }

    /// A thumbnail for an item, a folder or an object's item, uploaded as the viewer's snapshot
    /// and file pickers do (`post_thumbnail_image_coro`): the target asked for an uploader, the
    /// JPEG 2000 posted to it as `application/jp2`; a failed upload asks for a new uploader, three
    /// tries in all. The server sets the thumbnail itself; `new_asset` is the texture it made.
    pub async fn upload_thumbnail(
        &self,
        target: ThumbnailTarget,
        image: &[u8],
    ) -> Result<ThumbnailUpload, ClientError> {
        let cap = self
            .capability(ais::CAP_THUMBNAIL)
            .await?
            .ok_or_else(|| ClientError::Refused(format!("no {} capability", ais::CAP_THUMBNAIL)))?;
        let first = match target {
            ThumbnailTarget::Item(id) => ferro_llsd::llsd_map! { "item_id" => id },
            ThumbnailTarget::Category(id) => ferro_llsd::llsd_map! { "category_id" => id },
            ThumbnailTarget::Task { task, item } => {
                ferro_llsd::llsd_map! { "item_id" => item, "task_id" => task }
            }
        };
        let mut out = ThumbnailUpload::default();
        for attempt in 1..=3u32 {
            out.attempts = attempt;
            let (status, body) = crate::caps::post_llsd_raw(&self.http, &cap, &first)
                .await
                .map_err(|e| ClientError::Refused(format!("thumbnail uploader: {e}")))?;
            out.first_status = status;
            let v = from_xml(&body).unwrap_or(Llsd::Undef);
            let uploader = v["uploader"].as_str().to_owned();
            if !(200..300).contains(&status) || uploader.is_empty() {
                out.note = format!(
                    "no uploader: {status} {}",
                    crate::caps::body_snippet(&body, 200)
                );
                return Ok(out);
            }
            let resp = self
                .http
                .post(&uploader)
                .header("Content-Type", "application/jp2")
                .body(image.to_vec())
                .timeout(Duration::from_secs(60))
                .send()
                .await
                .map_err(|e| {
                    ClientError::Refused(format!("thumbnail upload: {}", e.without_url()))
                })?;
            let status = resp.status().as_u16();
            let bytes = resp.bytes().await.map_err(|e| {
                ClientError::Refused(format!("thumbnail upload: {}", e.without_url()))
            })?;
            let v = from_xml(&bytes).unwrap_or(Llsd::Undef);
            out.upload_status = Some(status);
            out.state = v["state"].as_str().to_owned();
            if (200..300).contains(&status) && out.state == "complete" {
                out.new_asset = Some(v["new_asset"].as_uuid()).filter(|a| !a.is_nil());
                out.note.clear();
                return Ok(out);
            }
            out.note = format!(
                "upload: {status} {}",
                crate::caps::body_snippet(&bytes, 200)
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok(out)
    }
}
