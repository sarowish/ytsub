use super::{Api, ApiBackend, Chapters, Format, VideoInfo};
use crate::api::{ChannelFeed, ChannelTab, load_more_progress_msg, rss};
use crate::http;
use crate::stream_formats::Formats;
use crate::video::{FetchedVideo, Video};
use crate::{CONFIG, TX, emit_msg};
use anyhow::{Context, Result};
use async_trait::async_trait;
use rand::prelude::*;
use reqwest::Client;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::Semaphore;

const API_BACKEND: ApiBackend = ApiBackend::Invidious;

fn extract_video(video_json: &Value) -> Result<FetchedVideo> {
    let is_upcoming = video_json["isUpcoming"]
        .as_bool()
        .context("Video is missing `isUpcoming`")?;
    let mut published = video_json["published"]
        .as_u64()
        .context("Video is missing `published`")?;
    let published_text = video_json
        .get("publishedText")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let mut length = video_json["lengthSeconds"]
        .as_u64()
        .context("Video is missing `lengthSeconds`")?;

    if is_upcoming {
        let premiere_timestamp = video_json["premiereTimestamp"]
            .as_u64()
            .context("Upcoming video is missing `premiereTimestamp`")?;

        // In Invidious API, all shorts are marked as upcoming but the published key needs to be
        // used for the release time. If the premiere timestamp is 0, assume it is a shorts.
        if premiere_timestamp != 0 {
            published = premiere_timestamp;
        }
    }

    if length == 0 {
        length = 60;
    }

    Ok(FetchedVideo {
        video: Video {
            video_id: video_json["videoId"]
                .as_str()
                .context("Video is missing `videoId`")?
                .to_owned(),
            title: video_json["title"]
                .as_str()
                .context("Video is missing `title`")?
                .to_owned(),
            published,
            length: Some(length as u32),
            members_only: false,
        },
        published_text,
    })
}

fn extract_tab(videos_array: &Value) -> Result<Vec<FetchedVideo>> {
    videos_array
        .as_array()
        .into_iter()
        .flatten()
        .map(extract_video)
        .collect()
}

#[derive(Clone)]
pub struct Instance {
    pub domain: String,
    client: Client,
    continuation: Option<String>,
    channel_permits: Arc<Semaphore>,
}

impl Instance {
    pub fn new(invidious_instances: &[String]) -> Result<Self> {
        let mut rng = rand::rng();
        let domain = invidious_instances[rng.random_range(0..invidious_instances.len())].clone();

        Ok(Self {
            domain,
            client: http::client()?,
            continuation: None,
            channel_permits: super::permits(CONFIG.invidious_concurrency),
        })
    }

    async fn get_tab_of_channel(&self, channel_id: &str, tab: ChannelTab) -> Result<Value> {
        let url = format!("{}/api/v1/channels/{}/{}", self.domain, channel_id, tab);

        let response = self.client.get(&url).send().await?;
        let mut value = response.error_for_status()?.json::<Value>().await?;

        Ok(value["videos"].take())
    }

    async fn get_more_videos_helper(
        &mut self,
        channel_id: &str,
        tab: ChannelTab,
    ) -> Result<Vec<FetchedVideo>> {
        let url = format!("{}/api/v1/channels/{}/{}", self.domain, channel_id, tab);
        let mut request = self.client.get(&url);

        if let Some(token) = &self.continuation {
            request = request.query(&[("continuation", token)]);
        }

        let response = request.send().await?;
        let value = response.error_for_status()?.json::<Value>().await?;

        self.continuation = value
            .get("continuation")
            .and_then(Value::as_str)
            .map(ToString::to_string);

        extract_tab(&value["videos"])
    }
}

#[async_trait]
impl Api for Instance {
    fn channel_permits(&self) -> Arc<Semaphore> {
        Arc::clone(&self.channel_permits)
    }

    async fn resolve_url(&self, channel_url: &str) -> Result<String> {
        let url = format!("{}/api/v1/resolveurl", self.domain);
        let response = self
            .client
            .get(&url)
            .query(&[("url", channel_url)])
            .send()
            .await?;

        let value: Value = response.error_for_status()?.json().await?;

        Ok(value["ucid"].as_str().unwrap().to_string())
    }

    async fn get_videos_of_channel(&mut self, channel_id: &str) -> Result<ChannelFeed> {
        let mut channel_feed = ChannelFeed::new(channel_id);

        for tab in CONFIG.tabs.iter().map(|tab| tab.bits().into()) {
            let videos_array = self.get_tab_of_channel(channel_id, tab).await?;

            *channel_feed.get_mut_videos(tab) = extract_tab(&videos_array)?;
        }

        Ok(channel_feed)
    }

    async fn get_videos_for_the_first_time(&mut self, channel_id: &str) -> Result<ChannelFeed> {
        let mut channel_feed = ChannelFeed::new(channel_id);

        for tab in CONFIG.tabs.iter().map(|tab| tab.bits().into()) {
            let videos_array = self.get_tab_of_channel(channel_id, tab).await?;

            if channel_feed.channel_title.is_none()
                && let Some(video) = videos_array.get(0)
            {
                channel_feed.channel_title = video["author"].as_str().map(ToString::to_string);
            }

            *channel_feed.get_mut_videos(tab) = extract_tab(&videos_array)?;
        }

        Ok(channel_feed)
    }

    async fn get_rss_feed_of_channel(&self, channel_id: &str) -> Result<ChannelFeed> {
        let url = format!("{}/feed/channel/{}", self.domain, channel_id);
        let response = self.client.get(&url).send().await?.error_for_status()?;

        Ok(rss::parse(&response.text().await?)?)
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

        let videos = self.get_more_videos_helper(channel_id, tab).await?;

        match tab {
            ChannelTab::Videos => feed.videos = videos,
            ChannelTab::Shorts => feed.shorts = videos,
            ChannelTab::Streams => feed.live_streams = videos,
        }

        let new_video_present = |videos: &[FetchedVideo]| {
            !videos
                .iter()
                .all(|video| present_videos.contains(&video.video_id))
        };

        let mut new = new_video_present(feed.get_videos(tab));
        let mut page = 2;

        while self.continuation.is_some()
            && let Ok(videos) = {
                emit_msg!(perm, load_more_progress_msg(get_all, page));
                self.get_more_videos_helper(channel_id, tab).await
            }
        {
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
        let url = format!("{}/api/v1/videos/{}", self.domain, video_id);
        let response = self.client.get(&url).send().await?;
        let status = response.status();
        let value = response.json::<Value>().await?;

        if !status.is_success() {
            let reason = value["error"].as_str().unwrap_or_default();
            anyhow::bail!("Stream formats are not available: {reason}");
        }

        let mut format_streams: Vec<Format> = value["formatStreams"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|format| Format::from_stream(format, API_BACKEND))
            .collect();

        let adaptive_formats = value["adaptiveFormats"].as_array().unwrap();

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

        format_streams.reverse();
        video_formats.reverse();

        let captions = value["captions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|caption| Format::from_caption(caption, API_BACKEND))
            .collect();

        let chapters = CONFIG
            .chapters
            .then(|| Chapters::try_from(value["description"].as_str()).ok())
            .flatten();

        Ok(VideoInfo::new(
            video_formats,
            audio_formats,
            format_streams,
            captions,
            chapters,
        ))
    }

    async fn get_caption_paths(&self, formats: &Formats) -> Vec<String> {
        formats
            .captions
            .get_checked_items()
            .iter()
            .map(|caption| format!("{}{}", self.domain, caption.get_url()))
            .collect()
    }

    async fn get_thumbnail(&self, video_id: &str) -> Result<Vec<u8>> {
        let url = format!("{}/vi/{video_id}/mqdefault.jpg", self.domain);

        let response = self.client.get(url).send().await?;
        Ok(response.error_for_status()?.bytes().await?.to_vec())
    }
}
