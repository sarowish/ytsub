use super::{Api, ApiBackend, ChannelFeed, ChannelTab, Chapters, Format, VideoInfo, rss};
use crate::TX;
use crate::api::load_more_progress_msg;
use crate::config::EnabledTabs;
use crate::emit_msg;
use crate::list::ListItem;
use crate::stream_formats::Formats;
use crate::{
    CONFIG, http, utils,
    video::{FetchedVideo, Video},
};
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use futures_util::FutureExt;
use futures_util::future::{join_all, select_ok};
use reqwest::Client;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use std::{io::Write, path::PathBuf};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use url::Url;

const API_BACKEND: ApiBackend = ApiBackend::Local;

enum InnertubeClient {
    Web,
    VisionOS,
}

impl InnertubeClient {
    fn get(self) -> Value {
        match self {
            Self::Web => serde_json::json!({
                "context": {
                    "client": {
                        "clientName": "WEB",
                        "clientVersion": "2.20260114.08.00",
                        "timeZone": "UTC",
                        "utcOffsetMinutes": 0
                    }
                }
            }),
            Self::VisionOS => serde_json::json!({
                "context": {
                    "client": {
                        "clientName": "VISIONOS",
                        "clientVersion": "1.02",
                        "deviceMake": "Apple",
                        "deviceModel": "RealityDevice17,1",
                        "userAgent": "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
                        "osName": "visionOS",
                        "osVersion": "26.5.23O471",
                    },
                },
            }),
        }
    }
}

#[derive(Clone)]
pub struct Local {
    client: Client,
    shorts_available: bool,
    streams_available: bool,
    continuation: Option<String>,
    /// Background fetch of the visitor ID for the next player request.
    ///
    /// YouTube asks most player requests without a visitor ID to sign in.
    /// Each request uses its own ID instead of reusing one YouTube may stop
    /// trusting, and the next ID is fetched ahead of time so playback
    /// doesn't wait for it.
    next_visitor_data: Arc<Mutex<Option<JoinHandle<Result<String>>>>>,
    channel_permits: Arc<Semaphore>,
    /// Limits how many titles are fetched at the same time.
    ///
    /// Channels have a separate limit, so that they don't wait behind the
    /// titles of all the videos found so far.
    title_permits: Arc<Semaphore>,
}

/// Runs `attempt`, and runs it a second time alongside the first if that takes
/// too long. Whichever succeeds first is used. The second attempt needs a permit,
/// and is skipped if the first one finishes before there is one.
///
/// A few requests take seconds to be answered, while a second identical one is
/// usually answered right away. This technique is known as request hedging.
async fn with_backup<T, F>(permits: &Semaphore, attempt: impl Fn() -> F + Send + Sync) -> Result<T>
where
    F: Future<Output = Result<T>> + Send,
{
    /// How long the first attempt can take before the second one starts.
    const DELAY: Duration = Duration::from_secs(1);

    let mut first = attempt().boxed();

    if let Ok(result) = timeout(DELAY, &mut first).await {
        return result;
    }

    // Without a connection, every first attempt fails. Not waiting any longer then
    // avoids a long queue of second attempts that would fail too.
    let _permit = tokio::select! {
        result = &mut first => return result,
        permit = permits.acquire() => permit?,
    };

    let (value, _) = select_ok([first, attempt().boxed()]).await?;
    Ok(value)
}

async fn fetch_visitor_data(client: Client) -> Result<String> {
    let url = "https://www.youtube.com/youtubei/v1/visitor_id";

    let response: Value = client
        .post(url)
        .json(&InnertubeClient::VisionOS.get())
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(reqwest::Error::without_url)?
        .json()
        .await
        .map_err(reqwest::Error::without_url)?;

    response["responseContext"]["visitorData"]
        .as_str()
        .filter(|visitor_data| !visitor_data.is_empty())
        .map(ToOwned::to_owned)
        .context("YouTube's response has no visitor ID")
}

fn extract_videos_tab(value: &[Value]) -> Result<Vec<FetchedVideo>> {
    let mut videos = Vec::new();

    for video in value {
        let title;
        let video_id;
        let length;
        let mut published_text = None;
        let mut published = utils::now()?;
        let mut members_only = false;

        let mut video = &video["richItemRenderer"]["content"];

        if let Some(video) = video.get("videoRenderer") {
            title = video["title"]["runs"][0]["text"]
                .as_str()
                .unwrap()
                .to_owned();

            video_id = video["videoId"].as_str().unwrap().to_owned();

            length = video["lengthText"]["simpleText"]
                .as_str()
                .and_then(utils::length_as_seconds);

            published_text = video
                .get("publishedTimeText")
                .and_then(|t| t.get("simpleText"))
                .and_then(|t| t.as_str())
                .map(ToOwned::to_owned);

            published = if let Some(t) = &published_text {
                utils::published_text_as_timestamp(t)?
            } else if let Some(time) = video["upcomingEventData"]["startTime"].as_str() {
                time.parse::<u64>()?
            } else {
                utils::now()?
            };

            let badges = video["badges"].as_array();

            members_only = badges.is_some_and(|badges| {
                badges.iter().any(|badge| {
                    badge["metadataBadgeRenderer"]["style"]
                        .as_str()
                        .is_some_and(|s| s == "BADGE_STYLE_TYPE_MEMBERS_ONLY")
                })
            });
        } else {
            video = &video["lockupViewModel"];

            title = video["metadata"]["lockupMetadataViewModel"]["title"]["content"]
                .as_str()
                .unwrap()
                .to_owned();

            video_id = video["contentId"].as_str().unwrap().to_owned();

            length = video["contentImage"]["thumbnailViewModel"]["overlays"][0]
                ["thumbnailBottomOverlayViewModel"]["badges"][0]["thumbnailBadgeViewModel"]["text"]
                .as_str()
                .and_then(utils::length_as_seconds)
                .or_else(|| {
                    video["rendererContext"]["accessibilityContext"]["label"]
                        .as_str()
                        .and_then(utils::length_from_accessibility_label)
                });

            let metadata_rows = &video["metadata"]["lockupMetadataViewModel"]["metadata"]["contentMetadataViewModel"]
                ["metadataRows"];

            for row in metadata_rows.as_array().unwrap() {
                if let Some(metadata_parts) = row.get("metadataParts").and_then(Value::as_array) {
                    for content in metadata_parts
                        .iter()
                        .filter_map(|value| value["text"]["content"].as_str())
                    {
                        if let Some(unix_time) = utils::premiere_text_as_timestamp(content)
                            .or_else(|| utils::published_text_as_timestamp(content).ok())
                        {
                            published = unix_time;
                            published_text = Some(content.to_owned());
                            break;
                        }
                    }
                } else if let Some(badges) = row.get("badges").and_then(Value::as_array) {
                    members_only = badges.iter().any(|value| {
                        value["badgeViewModel"]["badgeStyle"]
                            .as_str()
                            .is_some_and(|s| s == "BADGE_MEMBERS_ONLY")
                    });
                }
            }
        }

        videos.push(FetchedVideo {
            video: Video {
                video_id,
                title,
                published,
                length,
                members_only,
            },
            published_text,
        });
    }

    Ok(videos)
}

fn extract_shorts_tab(value: &[Value]) -> Result<Vec<FetchedVideo>> {
    let mut videos = Vec::new();

    for video in value {
        let video = &video["richItemRenderer"]["content"]["shortsLockupViewModel"];
        let overlay_metadata = &video["overlayMetadata"];

        let title = overlay_metadata["primaryText"]["content"]
            .as_str()
            .unwrap()
            .to_string();
        let video_id = video["onTap"]["innertubeCommand"]["reelWatchEndpoint"]["videoId"]
            .as_str()
            .unwrap()
            .to_string();

        let members_only = overlay_metadata["secondaryText"]["content"]
            .as_str()
            .is_some_and(|content| content.contains("Members only"));

        videos.push(FetchedVideo {
            video: Video {
                video_id,
                title,
                published: utils::now()?,
                length: None,
                members_only,
            },
            published_text: None,
        });
    }

    Ok(videos)
}

fn extract_streams_tab(value: &[Value]) -> Result<Vec<FetchedVideo>> {
    let mut videos = Vec::new();

    for video in value {
        let title;
        let video_id;
        let length;
        let mut published = utils::now()?;
        let mut members_only = false;

        let video = &video["richItemRenderer"]["content"];

        if let Some(video) = video.get("lockupViewModel") {
            title = video["metadata"]["lockupMetadataViewModel"]["title"]["content"]
                .as_str()
                .unwrap()
                .to_owned();

            video_id = video["contentId"].as_str().unwrap().to_owned();

            length = video["contentImage"]["thumbnailViewModel"]["overlays"][0]
                ["thumbnailBottomOverlayViewModel"]["badges"][0]["thumbnailBadgeViewModel"]["text"]
                .as_str()
                .and_then(utils::length_as_seconds)
                .or_else(|| {
                    video["rendererContext"]["accessibilityContext"]["label"]
                        .as_str()
                        .and_then(utils::length_from_accessibility_label)
                });

            let metadata_rows = &video["metadata"]["lockupMetadataViewModel"]["metadata"]["contentMetadataViewModel"]
                ["metadataRows"];

            for row in metadata_rows.as_array().unwrap() {
                if let Some(metadata_parts) = row.get("metadataParts").and_then(Value::as_array) {
                    for content in metadata_parts
                        .iter()
                        .filter_map(|value| value["text"]["content"].as_str())
                    {
                        if let Some(unix_time) =
                            utils::premiere_text_as_timestamp(content).or_else(|| {
                                content.split_once(' ').map(|(_, s)| s).and_then(|content| {
                                    utils::published_text_as_timestamp(content).ok()
                                })
                            })
                        {
                            published = unix_time;
                            break;
                        }
                    }
                } else if let Some(badges) = row.get("badges").and_then(Value::as_array) {
                    members_only = badges.iter().any(|value| {
                        value["badgeViewModel"]["badgeStyle"]
                            .as_str()
                            .is_some_and(|s| s == "BADGE_MEMBERS_ONLY")
                    });
                }
            }
        } else if let Some(video) = video.get("videoRenderer") {
            title = video["title"]["runs"][0]["text"]
                .as_str()
                .unwrap()
                .to_string();
            video_id = video["videoId"].as_str().unwrap().to_string();

            published = if let Some(t) = video.get("publishedTimeText") {
                let published_text = t["simpleText"].as_str().unwrap().split_once(' ').unwrap().1;
                utils::published_text_as_timestamp(published_text)?
            } else if let Some(time) = video["upcomingEventData"]["startTime"].as_str() {
                time.parse::<u64>().unwrap()
            } else {
                utils::now()?
            };

            length = video
                .get("lengthText")
                .and_then(|v| v["simpleText"].as_str())
                .and_then(utils::length_as_seconds);

            let badges = video["badges"].as_array();

            members_only = badges.is_some_and(|badges| {
                badges.iter().any(|badge| {
                    badge["metadataBadgeRenderer"]["style"]
                        .as_str()
                        .is_some_and(|s| s == "BADGE_STYLE_TYPE_MEMBERS_ONLY")
                })
            });
        } else {
            continue;
        }

        videos.push(FetchedVideo {
            video: Video {
                video_id,
                title,
                published,
                length,
                members_only,
            },
            published_text: None,
        });
    }

    Ok(videos)
}

fn extract_continuation_token(value: &[Value]) -> Option<String> {
    value
        .last()
        .and_then(|video| video.get("continuationItemRenderer"))
        .and_then(|value| value["continuationEndpoint"]["continuationCommand"]["token"].as_str())
        .map(ToString::to_string)
}

fn get_tab_by_title<'a>(value: &'a Value, title: &str) -> Option<&'a Value> {
    let tabs = value["contents"]["twoColumnBrowseResultsRenderer"]["tabs"].as_array()?;

    for tab in tabs {
        let tab = &tab["tabRenderer"];
        if matches!(tab["title"].as_str(), Some(s) if s == title) {
            return Some(tab);
        }
    }

    None
}

fn extract_videos_from_tab(tab: &Value) -> Option<&[Value]> {
    tab["content"]["richGridRenderer"]["contents"]
        .as_array()
        .map(Vec::as_slice)
}

impl Local {
    pub fn new() -> Result<Self> {
        Ok(Self {
            client: http::client()?,
            shorts_available: false,
            streams_available: false,
            continuation: None,
            next_visitor_data: Arc::default(),
            channel_permits: super::permits(CONFIG.local_concurrency),
            title_permits: super::permits(CONFIG.local_concurrency),
        })
    }

    fn lock_next_visitor_data(&self) -> MutexGuard<'_, Option<JoinHandle<Result<String>>>> {
        self.next_visitor_data
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns an unused visitor ID and, if that succeeds, starts fetching the
    /// next one.
    async fn take_visitor_data(&self) -> Result<String> {
        let pending = self.lock_next_visitor_data().take();

        let visitor_data = match pending {
            // A fetch that's still running is recent, so its result is used as is.
            Some(handle) if !handle.is_finished() => {
                handle.await.unwrap_or_else(|error| Err(error.into()))
            }
            // A finished fetch may have run long ago. Its ID is still fine to use,
            // but its error may no longer apply, so a failed one is fetched again.
            Some(handle) => match handle.await {
                Ok(Ok(visitor_data)) => Ok(visitor_data),
                _ => fetch_visitor_data(self.client.clone()).await,
            },
            None => fetch_visitor_data(self.client.clone()).await,
        };

        // After a failure, the next playback fetches on the spot instead of
        // waiting for a background fetch that is likely to fail too.
        if visitor_data.is_ok() {
            self.lock_next_visitor_data()
                .get_or_insert_with(|| tokio::spawn(fetch_visitor_data(self.client.clone())));
        }

        visitor_data
    }

    async fn post_player(&self, video_id: &str, visitor_data: Option<&str>) -> Result<Value> {
        let url = "https://www.youtube.com/youtubei/v1/player";

        let mut data = InnertubeClient::VisionOS.get();
        data["videoId"] = Value::from(video_id);

        let mut request = self.client.post(url);

        if let Some(visitor_data) = visitor_data {
            data["context"]["client"]["visitorData"] = Value::from(visitor_data);
            request = request.header("X-Goog-Visitor-Id", visitor_data);
        }

        let response = request.json(&data).send().await?;

        Ok(response.error_for_status()?.json().await?)
    }

    pub async fn post_browse(&self, items: &[(&str, &str)]) -> Result<Value> {
        /// Limits how many second requests run at the same time, so that a slow
        /// connection isn't slowed down further by sending every request twice.
        static BACKUP_PERMITS: Semaphore = Semaphore::const_new(4);

        let url = "https://www.youtube.com/youtubei/v1/browse?key=AIzaSyAO_FJ2SlqU8Q4STEHLGCilw_Y9_11qcW8&prettyPrint=false";

        let mut data = InnertubeClient::Web.get();
        let map = data.as_object_mut().unwrap();

        for (key, value) in items {
            map.insert((*key).to_string(), Value::String((*value).to_string()));
        }

        with_backup(&BACKUP_PERMITS, || async {
            let response = self.client.post(url).json(&data).send().await?;
            Ok(response.error_for_status()?.json().await?)
        })
        .await
    }

    pub async fn post_oembed(&self, video_id: &str) -> Result<Value> {
        let url = "https://www.youtube.com/oembed";
        let video_url = format!("https://www.youtube.com/watch?v={video_id}");

        let response = self
            .client
            .get(url)
            .query(&[("url", &video_url)])
            .send()
            .await?;

        Ok(response.error_for_status()?.json().await?)
    }

    pub async fn get_original_title(&self, video_id: &str) -> Result<String> {
        let _permit = self.title_permits.acquire().await?;
        let response = self.post_oembed(video_id).await?;

        let title = response
            .get("title")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("Couldn't extract title from response"))?;

        Ok(title.to_owned())
    }

    async fn get_videos_tab(
        &mut self,
        channel_id: &str,
        channel_title: &mut Option<String>,
    ) -> Result<Vec<FetchedVideo>> {
        let response = self
            .post_browse(&[("browseId", channel_id), ("params", "EgZ2aWRlb3PyBgQKAjoA")])
            .await?;

        if let Some(alerts) = response["alerts"].as_array() {
            for alert in alerts.iter().filter_map(|alert| alert.get("alertRenderer")) {
                if alert["type"].as_str().is_some_and(|s| s == "ERROR") {
                    bail!(alert["text"]["simpleText"].as_str().map_or_else(
                        || "Error when getting videos tab".to_string(),
                        ToString::to_string
                    ));
                }
            }
        }

        let mut videos = get_tab_by_title(&response, "Videos")
            .and_then(|tab| extract_videos_from_tab(tab))
            .unwrap_or_default();

        *channel_title = response["metadata"]["channelMetadataRenderer"]["title"]
            .as_str()
            .map(std::string::ToString::to_string);

        if get_tab_by_title(&response, "Shorts").is_some() {
            self.shorts_available = true;
        }

        if get_tab_by_title(&response, "Live").is_some() {
            self.streams_available = true;
        }

        if let Some(token) = extract_continuation_token(videos) {
            self.continuation = Some(token);
            videos = videos.split_last().unwrap().1;
        }

        extract_videos_tab(videos)
    }

    async fn get_shorts_tab(&mut self, channel_id: &str) -> Result<Vec<FetchedVideo>> {
        let response = self
            .post_browse(&[
                ("browseId", channel_id),
                ("params", "EgZzaG9ydHPyBgUKA5oBAA"),
            ])
            .await?;

        let Some(mut shorts) =
            get_tab_by_title(&response, "Shorts").and_then(|tab| extract_videos_from_tab(tab))
        else {
            return Ok(Vec::new());
        };

        if let Some(token) = extract_continuation_token(shorts) {
            self.continuation = Some(token);
            shorts = shorts.split_last().unwrap().1;
        }

        extract_shorts_tab(shorts)
    }

    async fn get_streams_tab(&mut self, channel_id: &str) -> Result<Vec<FetchedVideo>> {
        let response = self
            .post_browse(&[
                ("browseId", channel_id),
                ("params", "EgdzdHJlYW1z8gYECgJ6AA"),
            ])
            .await?;

        let Some(mut streams) =
            get_tab_by_title(&response, "Live").and_then(|tab| extract_videos_from_tab(tab))
        else {
            return Ok(Vec::new());
        };

        if let Some(token) = extract_continuation_token(streams) {
            self.continuation = Some(token);
            streams = streams.split_last().unwrap().1;
        }

        extract_streams_tab(streams)
    }

    async fn get_continuation(&mut self, tab: ChannelTab) -> Result<Vec<FetchedVideo>> {
        let Some(continuation_token) = &self.continuation else {
            return Err(anyhow::anyhow!("No continuation token"));
        };

        let response = self
            .post_browse(&[("continuation", continuation_token)])
            .await?;

        let mut videos = response["onResponseReceivedActions"][0]["appendContinuationItemsAction"]
            ["continuationItems"]
            .as_array()
            .unwrap()
            .as_slice();

        self.continuation = extract_continuation_token(videos);

        if self.continuation.is_some() {
            videos = videos.split_last().unwrap().1;
        }

        match tab {
            ChannelTab::Videos => extract_videos_tab(videos),
            ChannelTab::Shorts => extract_shorts_tab(videos),
            ChannelTab::Streams => extract_streams_tab(videos),
        }
    }

    pub async fn get_caption(
        &self,
        url: &str,
        video_id: &str,
        language_code: &str,
    ) -> Result<PathBuf> {
        let dir_path = utils::get_cache_dir()?.join("caption");
        if !dir_path.exists() {
            std::fs::create_dir_all(&dir_path)?;
        }

        let path = dir_path.join(format!("{video_id}_{language_code}.vtt"));

        if matches!(path.try_exists(), Ok(true)) {
            return Ok(path);
        }

        let mut url = Url::parse(url)?;

        let params: Vec<_> = url
            .query_pairs()
            .into_owned()
            .filter(|(key, _)| key != "fmt")
            .collect();

        url.query_pairs_mut()
            .clear()
            .extend_pairs(params)
            .append_pair("fmt", "vtt");

        let response = self.client.get(url).send().await?.error_for_status()?;

        let caption = response.text().await?;
        let valid_header = caption.starts_with("WEBVTT");

        anyhow::ensure!(valid_header, "Caption response missing the WebVTT header");

        let mut file = std::fs::File::create(&path)?;
        file.write_all(caption.as_bytes())?;

        Ok(path)
    }
}

#[async_trait]
impl Api for Local {
    fn channel_permits(&self) -> Arc<Semaphore> {
        Arc::clone(&self.channel_permits)
    }

    async fn resolve_url(&self, channel_url: &str) -> Result<String> {
        let url = "https://www.youtube.com/youtubei/v1/navigation/resolve_url";

        let data = serde_json::json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": "2.20240304.00.00"
                },
            },
            "url": channel_url
        });

        let response = self.client.post(url).json(&data).send().await?;
        let value = response.json::<Value>().await?;
        let endpoint = &value["endpoint"];

        if let Some(browse_endpoint) = endpoint.get("browseEndpoint") {
            let channel_id = browse_endpoint["browseId"].as_str().unwrap().to_string();
            Ok(channel_id)
        } else if let Some(url_endpoint) = endpoint.get("urlEndpoint") {
            Box::pin(self.resolve_url(url_endpoint["url"].as_str().unwrap())).await
        } else {
            Err(anyhow::anyhow!("Couldn't resolve url"))
        }
    }

    async fn get_videos_for_the_first_time(&mut self, channel_id: &str) -> Result<ChannelFeed> {
        let mut channel_feed = self.get_videos_of_channel(channel_id).await?;

        if CONFIG.tabs.contains(EnabledTabs::VIDEOS) && self.continuation.is_some() {
            let videos = self.get_continuation(ChannelTab::Videos).await?;
            channel_feed.extend_videos(videos, ChannelTab::Videos);
        }

        Ok(channel_feed)
    }

    async fn get_videos_of_channel(&mut self, channel_id: &str) -> Result<ChannelFeed> {
        let mut channel_title = None;
        let mut videos = self.get_videos_tab(channel_id, &mut channel_title).await?;
        let continuation = self.continuation.take();

        if !CONFIG.tabs.contains(EnabledTabs::VIDEOS) {
            videos.clear();
        }

        let mut feed = ChannelFeed::new(channel_id)
            .channel_title(channel_title)
            .videos(videos);

        if CONFIG.tabs.contains(EnabledTabs::SHORTS) && self.shorts_available {
            feed.shorts = self.get_shorts_tab(channel_id).await?;
        }

        if CONFIG.tabs.contains(EnabledTabs::STREAMS) && self.streams_available {
            feed.live_streams = self.get_streams_tab(channel_id).await?;
        }

        self.continuation = continuation;

        Ok(feed)
    }

    async fn get_rss_feed_of_channel(&self, channel_id: &str) -> Result<ChannelFeed> {
        let url = format!("https://www.youtube.com/feeds/videos.xml?channel_id={channel_id}");
        let response = self.client.get(&url).send().await?.error_for_status()?;

        let mut channel_feed = rss::parse(&response.text().await?)?;
        channel_feed.channel_id = Some(channel_id.to_string());

        Ok(channel_feed)
    }

    async fn get_more_videos(
        &mut self,
        channel_id: &str,
        tab: ChannelTab,
        present_videos: &HashSet<String>,
        get_all: bool,
    ) -> Result<ChannelFeed> {
        let mut feed = ChannelFeed::new(channel_id);
        emit_msg!(perm, load_more_progress_msg(get_all, 1));

        match tab {
            ChannelTab::Videos => feed.videos = self.get_videos_tab(channel_id, &mut None).await?,
            ChannelTab::Shorts => feed.shorts = self.get_shorts_tab(channel_id).await?,
            ChannelTab::Streams => feed.live_streams = self.get_streams_tab(channel_id).await?,
        }

        let new_video_present = |videos: &[FetchedVideo]| {
            !videos
                .iter()
                .all(|video| present_videos.contains(&video.video_id))
        };

        let mut new = new_video_present(feed.get_videos(tab));
        let mut page = 2;

        while let Ok(videos) = {
            emit_msg!(perm, load_more_progress_msg(get_all, page));
            self.get_continuation(tab).await
        } {
            page += 1;
            new = new || new_video_present(&videos);
            feed.extend_videos(videos, tab);

            if !get_all && new {
                return Ok(feed);
            }
        }

        if !new {
            feed.get_mut_videos(tab).clear();
        }

        Ok(feed)
    }

    async fn get_video_formats(&self, video_id: &str) -> Result<VideoInfo> {
        let visitor_data = self.take_visitor_data().await;
        let response = self
            .post_player(video_id, visitor_data.as_deref().ok())
            .await?;

        let formats = response["streamingData"]
            .get("formats")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|format| Format::from_stream(format, API_BACKEND))
            .rev()
            .collect();

        let Some(adaptive_formats) = response["streamingData"]["adaptiveFormats"].as_array() else {
            let reason = response["playabilityStatus"]["reason"]
                .as_str()
                .unwrap_or_default();
            let reason = match (reason, &visitor_data) {
                ("Sign in to confirm you’re not a bot", Err(error)) => format!(
                    "YouTube requires sign-in, likely because getting a visitor ID failed: {}",
                    error.root_cause()
                ),
                ("Sign in to confirm you’re not a bot", Ok(_)) => String::from(
                    "YouTube is temporarily requiring sign-in for video requests from your network. Try again later, or use a proxy or VPN.",
                ),
                (reason, _) => reason.to_owned(),
            };

            anyhow::bail!("Stream formats are not available: {reason}")
        };

        let mut video_formats = Vec::new();
        let mut audio_formats = Vec::new();

        for format in adaptive_formats {
            if format.get("qualityLabel").is_some()
                && let Some(format) = Format::from_video(format, API_BACKEND)
            {
                video_formats.push(format);
            } else if format.get("audioQuality").is_some()
                && let Some(format) = Format::from_audio(format, API_BACKEND)
            {
                audio_formats.push(format);
            }
        }

        let captions = response["captions"]["playerCaptionsTracklistRenderer"]["captionTracks"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .filter_map(|caption| Format::from_caption(caption, API_BACKEND))
            .collect();

        let chapters = CONFIG
            .chapters
            .then(|| Chapters::try_from(response["videoDetails"]["shortDescription"].as_str()).ok())
            .flatten();

        Ok(VideoInfo::new(
            video_formats,
            audio_formats,
            formats,
            captions,
            chapters,
        ))
    }

    async fn get_caption_paths(&self, formats: &Formats) -> Vec<String> {
        let captions = formats.captions.get_checked_items();

        join_all(captions.iter().map(|captions| async {
            self.get_caption(
                captions.get_url(),
                &formats.spec.metadata.video_id,
                captions.id(),
            )
            .await
        }))
        .await
        .into_iter()
        .filter_map(Result::ok)
        .map(|path| path.to_string_lossy().to_string())
        .collect()
    }

    async fn get_thumbnail(&self, video_id: &str) -> Result<Vec<u8>> {
        let url = format!("https://i.ytimg.com/vi/{video_id}/mqdefault.jpg");

        let response = self.client.get(url).send().await?;
        Ok(response.error_for_status()?.bytes().await?.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::time::sleep;

    /// Runs [`with_backup`] with attempts that each finish with a result after a
    /// number of milliseconds.
    async fn run(attempts: [(u64, Result<&'static str, &'static str>); 2]) -> Result<&'static str> {
        let started = AtomicUsize::new(0);

        with_backup(&Semaphore::new(1), || {
            let (duration, result) = attempts[started.fetch_add(1, Ordering::Relaxed)];

            async move {
                sleep(Duration::from_millis(duration)).await;
                result.map_err(anyhow::Error::msg)
            }
        })
        .await
    }

    #[tokio::test(start_paused = true)]
    async fn backup_is_only_used_when_the_first_request_stalls() {
        let result = run([(4000, Ok("first")), (200, Ok("backup"))]).await;
        assert_eq!(result.unwrap(), "backup");

        let result = run([(200, Err("failed")), (200, Ok("backup"))]).await;
        assert!(result.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn one_failure_does_not_fail_a_request_with_a_backup() {
        let result = run([(1100, Err("failed")), (200, Ok("backup"))]).await;
        assert_eq!(result.unwrap(), "backup");

        let result = run([(1500, Ok("first")), (200, Err("failed"))]).await;
        assert_eq!(result.unwrap(), "first");
    }

    #[tokio::test(start_paused = true)]
    async fn failed_requests_stop_waiting_for_a_backup() {
        let permits = Semaphore::new(1);
        let started = AtomicUsize::new(0);

        join_all((0..3).map(|_| {
            with_backup(&permits, || async {
                started.fetch_add(1, Ordering::Relaxed);
                sleep(Duration::from_secs(5)).await;
                bail!("failed") as Result<()>
            })
        }))
        .await;

        // Only one of the three requests gets the permit for a second attempt.
        assert_eq!(started.into_inner(), 4);
    }
}
