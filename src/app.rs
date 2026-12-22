use crate::api::{ApiBackend, ChannelFeed};
use crate::channel::{Channel, ChannelTab, HideVideos, RefreshState, tabs_to_be_loaded};
use crate::client::FormatAction;
use crate::emulator::Emulator;
use crate::help::HelpWindowState;
use crate::import::{self, ImportItem};
use crate::input::{Input, InputChange, InputMode};
use crate::list::{
    ListItem, SearchableList, Selectable, SelectionItem, SelectionList, SelectionMode, StatefulList,
};
use crate::message::Message;
use crate::mpv::{PlaybackPhase, PlaybackState, PlaybackUpdate};
use crate::progress::{ProgressActions, ProgressTracker};
use crate::search::{LastSearch, SearchDirection, SearchList, SearchUpdate};
use crate::stream_formats::{FormatList, Formats};
use crate::thumbnail::ThumbnailState;
use crate::video::{FetchedVideo, PlaybackSpec, Video, VideoListItem, VideoMetadata};
use crate::{CLAP_ARGS, CONFIG, IoEvent, database, utils};
use anyhow::{Context, Result};
use ratatui::widgets::{ListState, TableState};
use rusqlite::Connection;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::mem;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::Instant;

pub struct App {
    pub emulator: Option<Emulator>,
    pub channels: SearchableList<Channel, ListState>,
    pub tabs: Tabs,
    pub tags: SelectionList<String>,
    pub selected: Selected,
    pub mode: Mode,
    pub conn: Connection,
    pub thumbnail: ThumbnailState,
    pub thumbnail_clear_deadline: Option<Instant>,
    pub message: Message,
    pub playback_state: PlaybackState,
    progress_tracker: ProgressTracker,
    pub input: Input,
    pub input_mode: InputMode,
    pub prev_input_mode: InputMode,
    pub help_window_state: HelpWindowState,
    pub import_state: SelectionList<ImportItem>,
    new_video_ids: HashSet<String>,
    channels_with_new_videos: HashSet<String>,
    search_target: Option<SearchTarget>,
    last_search: Option<LastSearch>,
    pub hide_videos: HideVideos,
    io_tx: UnboundedSender<IoEvent>,
    pub channel_selection: SelectionList<Channel>,
    pub stream_formats: Formats,
}

impl App {
    pub fn new(io_tx: UnboundedSender<IoEvent>) -> Result<Self> {
        let mut app = Self::with_connection(database::open_db(&CONFIG.database)?, io_tx);

        if CLAP_ARGS.contains_id("tick_rate")
            || CLAP_ARGS.contains_id("highlight_symbol")
            || CLAP_ARGS.contains_id("request_timeout")
        {
            app.set_warning_message(
                "--tick-rate, --request-timeout and --highlight-symbol arguments are deprecated. \
                Set them in the config file.",
            );
        }

        app.load_channels();

        match CONFIG.mode {
            Mode::Subscriptions => {
                app.set_mode_subs();
                app.on_change_channel();
            }
            Mode::LatestVideos => {
                app.set_mode_latest_videos();
                app.on_change_video();
            }
        }

        if CONFIG.refresh_on_launch {
            app.refresh_channels();
        }

        app.tags = SelectionList::new(
            database::get_tags(&app.conn)?,
            SelectionMode::Multiple,
            false,
        );

        Ok(app)
    }

    /// Creates the app without loading anything from the database.
    fn with_connection(conn: Connection, io_tx: UnboundedSender<IoEvent>) -> Self {
        let hide_videos = match (CONFIG.hide_watched, CONFIG.hide_members_only) {
            (true, true) => HideVideos::all(),
            (true, false) => HideVideos::WATCHED,
            (false, true) => HideVideos::MEMBERS_ONLY,
            (false, false) => HideVideos::empty(),
        };

        Self {
            emulator: None,
            channels: SearchableList::with_items(Vec::default()),
            tabs: Tabs::default(),
            tags: SelectionList::default(),
            selected: Selected::default(),
            mode: Mode::default(),
            conn,
            thumbnail: ThumbnailState::Unavailable,
            thumbnail_clear_deadline: None,
            message: Message::new(),
            playback_state: PlaybackState::default(),
            progress_tracker: ProgressTracker::default(),
            input: Input::default(),
            input_mode: InputMode::Normal,
            prev_input_mode: InputMode::Normal,
            search_target: None,
            last_search: None,
            new_video_ids: HashSet::default(),
            channels_with_new_videos: HashSet::default(),
            hide_videos,
            io_tx,
            help_window_state: HelpWindowState::new(),
            import_state: SelectionList::default(),
            channel_selection: SelectionList::default(),
            stream_formats: Formats::default(),
        }
    }

    fn search_list(&self, target: SearchTarget) -> Option<&dyn SearchList> {
        match target {
            SearchTarget::Channels => Some(&self.channels),
            SearchTarget::Videos(channel_tab) => self
                .tabs
                .videos_for_tab(channel_tab)
                .map(|list| list as &dyn SearchList),
            SearchTarget::Import => Some(&self.import_state),
            SearchTarget::Tags => Some(&self.tags),
            SearchTarget::ChannelSelection => Some(&self.channel_selection),
            SearchTarget::Formats(target) => Some(self.stream_formats.list(target)),
        }
    }

    fn search_list_mut(&mut self, target: SearchTarget) -> Option<&mut dyn SearchList> {
        match target {
            SearchTarget::Channels => Some(&mut self.channels),
            SearchTarget::Videos(channel_tab) => self
                .tabs
                .videos_for_tab_mut(channel_tab)
                .map(|list| list as &mut dyn SearchList),
            SearchTarget::Import => Some(&mut self.import_state),
            SearchTarget::Tags => Some(&mut self.tags),
            SearchTarget::ChannelSelection => Some(&mut self.channel_selection),
            SearchTarget::Formats(target) => Some(self.stream_formats.list_mut(target)),
        }
    }

    fn active_search_list(&self) -> Option<&dyn SearchList> {
        self.search_list(self.search_target?)
    }

    fn active_search_list_mut(&mut self) -> Option<&mut dyn SearchList> {
        self.search_list_mut(self.search_target?)
    }

    /// Subscribes to the channel and saves its videos. Returns whether the channel was
    /// added, even if its videos couldn't be saved.
    pub fn add_channel(&mut self, channel_feed: ChannelFeed) -> bool {
        let channel_id = channel_feed.channel_id.clone().unwrap();
        let channel = Channel::new(
            channel_id.clone(),
            channel_feed.channel_title.clone().unwrap(),
            None,
        );

        if let Err(e) = database::create_channel(&self.conn, &channel) {
            self.set_error_message(&e.to_string());
            return false;
        }

        if self.channels.update_items(|items| items.push(channel)) {
            self.on_change_channel();
        }

        self.finish_channel_refresh(&channel_id, channel_feed);

        true
    }

    /// Saves the videos fetched for a channel, then marks the channel as refreshed, or
    /// as failed if any of them couldn't be saved. Returns whether all of them were
    /// saved.
    pub fn finish_channel_refresh(&mut self, channel_id: &str, channel_feed: ChannelFeed) -> bool {
        let saved = self.add_tabs(channel_feed);

        let refresh_state = if saved {
            RefreshState::Completed
        } else {
            RefreshState::Failed
        };
        self.set_channel_refresh_state(channel_id, refresh_state);

        saved
    }

    /// Saves the videos in the feed and shows them. Returns whether all of them were
    /// saved.
    pub fn add_tabs(&mut self, mut channel_feed: ChannelFeed) -> bool {
        let mut change = VideosChange::None;
        let mut all_saved = true;

        for tab in [ChannelTab::Videos, ChannelTab::Shorts, ChannelTab::Streams] {
            match self.add_videos(&mut channel_feed, tab) {
                Ok(tab_change) => change = change.max(tab_change),
                Err(e) => {
                    self.set_error_message(&e.to_string());
                    all_saved = false;
                }
            }
        }

        if change != VideosChange::None {
            self.show_changed_videos(channel_feed.channel_id.as_ref().unwrap(), change);
        }

        all_saved
    }

    /// Updates the lists after a channel's saved videos changed.
    fn show_changed_videos(&mut self, channel_id: &str, change: VideosChange) {
        if change == VideosChange::Added {
            if self.channels.find_by_id(channel_id).is_none() {
                self.channels_with_new_videos.insert(channel_id.to_owned());
                return;
            }

            if self.move_channel_to_top(channel_id) {
                self.on_change_channel();
                return;
            }
        }

        if !self.is_showing_videos_of(channel_id) {
            return;
        }

        if change == VideosChange::Added {
            self.reload_videos();
        } else if self.load_videos(true) {
            self.on_change_video();
        }
    }

    fn add_videos(
        &mut self,
        channel_feed: &mut ChannelFeed,
        tab: ChannelTab,
    ) -> Result<VideosChange> {
        let videos = match tab {
            ChannelTab::Videos => &mut channel_feed.videos,
            ChannelTab::Shorts => &mut channel_feed.shorts,
            ChannelTab::Streams => &mut channel_feed.live_streams,
        };

        if videos.is_empty() {
            return Ok(VideosChange::None);
        }

        let channel_id = channel_feed.channel_id.as_ref().unwrap();
        let present_videos = database::get_videos(&self.conn, channel_id, tab)?;

        // Videos sharing the same published text has the same unix time. Because of this, to
        // preserve a new video's order relative to the other videos sharing the same published
        // text, they need to be replaced in the database.
        let mut timestamps: HashMap<u64, Vec<FetchedVideo>> = HashMap::new();
        let mut to_be_added = HashSet::new();
        let mut added_new_video = false;

        for video in videos.drain(..) {
            if let Some(p_video) = present_videos
                .iter()
                .find(|p_video| p_video.video_id == video.video_id)
            {
                if p_video.needs_update(&video) {
                    to_be_added.insert(video.published);
                }
            } else {
                if CONFIG.prefer_original_titles {
                    self.dispatch(IoEvent::GetVideoTitle(video.video_id.clone()));
                }

                self.new_video_ids.insert(video.video_id.clone());
                added_new_video = true;
                to_be_added.insert(video.published);
            }

            timestamps.entry(video.published).or_default().push(video);
        }

        let videos = timestamps
            .into_iter()
            .filter(|(date, _)| to_be_added.contains(date))
            .flat_map(|(_, video)| video)
            .map(|FetchedVideo { video, .. }| video)
            .collect::<Vec<Video>>();

        if videos.is_empty() {
            return Ok(VideosChange::None);
        }

        database::add_videos(&self.conn, channel_id, &videos, tab)?;

        Ok(if added_new_video {
            VideosChange::Added
        } else {
            VideosChange::Updated
        })
    }

    /// Checks whether the current view can contain videos of the channel.
    fn is_showing_videos_of(&self, channel_id: &str) -> bool {
        match self.mode {
            Mode::Subscriptions => self
                .get_current_channel()
                .is_some_and(|channel| channel.channel_id == channel_id),
            Mode::LatestVideos => true,
        }
    }

    pub fn get_more_videos(&mut self, get_all: bool) {
        if let Some(current_channel) = self.channels.get_selected()
            && let Some(tab) = self.tabs.get_selected()
        {
            let channel_id = current_channel.channel_id.clone();
            let present_videos = if self.hide_videos.is_empty() {
                tab.videos
                    .list()
                    .items
                    .iter()
                    .map(|video| video.video_id.clone())
                    .collect()
            } else {
                match database::get_videos(&self.conn, &current_channel.channel_id, tab.variant) {
                    Ok(videos) => videos
                        .into_iter()
                        .map(|VideoListItem { video, .. }| video.video_id)
                        .collect(),
                    Err(e) => {
                        self.set_error_message(&e.to_string());
                        return;
                    }
                }
            };

            self.dispatch(IoEvent::LoadMoreVideos(
                channel_id,
                tab.variant,
                present_videos,
                get_all,
            ));
        }
    }

    pub fn delete_selected_video(&mut self) {
        if let Some(videos) = self.tabs.selected_videos_mut()
            && let Some(idx) = videos.selected()
        {
            if let Err(e) = database::delete_video(&self.conn, &videos.items()[idx].video_id) {
                self.set_error_message(&e.to_string());
                return;
            }

            videos.update_items(|items| {
                items.remove(idx);
            });

            self.on_change_video();
        }
    }

    fn move_channel_to_top(&mut self, channel_id: &str) -> bool {
        let index = self.channels.find_by_id(channel_id).unwrap();

        let selection_changed = self.channels.update_items(|items| {
            let mut channel = items.remove(index);
            channel.new_video |= true;
            items.insert(0, channel);
        });

        self.channels_with_new_videos.insert(channel_id.to_owned());

        selection_changed
    }

    pub fn load_channels(&mut self) {
        let selected_tags: Vec<&str> = self
            .tags
            .get_checked_items()
            .iter()
            .map(|tag| tag.as_str())
            .collect();

        match database::get_channels(&self.conn, &selected_tags) {
            Ok(mut channels) => {
                for channel in &mut channels {
                    channel.new_video = self.channels_with_new_videos.contains(&channel.channel_id);
                }

                self.channels.reset_with_items(channels);
            }
            Err(e) => self.set_error_message(&e.to_string()),
        }
    }

    fn reload_channels(&mut self) {
        let id_of_current_channel = self
            .get_current_channel()
            .map(|channel| channel.channel_id.clone());

        self.load_channels();

        if let Some(id) = id_of_current_channel {
            let current_index = self.channels.find_by_id(&id);

            if let Some(index) = current_index {
                self.channels.select_with_index(index);
            } else {
                self.channels.check_bounds();
            }
        }

        self.on_change_channel();
    }

    pub fn set_mode_subs(&mut self) {
        if !matches!(self.mode, Mode::Subscriptions) {
            self.mode = Mode::Subscriptions;
            self.selected = Selected::Channels;
            self.channels.unselect();
            self.select_first();
        }
    }

    pub fn set_mode_latest_videos(&mut self) {
        if !matches!(self.mode, Mode::LatestVideos) {
            self.mode = Mode::LatestVideos;
            self.selected = Selected::Videos;
            self.load_videos(false);
            self.on_change_video();
        }
    }

    pub fn get_current_channel(&self) -> Option<&Channel> {
        self.channels.get_selected()
    }

    pub fn get_current_video(&self) -> Option<&VideoListItem> {
        self.tabs.get_selected_video()
    }

    pub fn handle_playback_update(&mut self, update: PlaybackUpdate) {
        let PlaybackUpdate { state, cause } = update;

        let video_id = state
            .metadata
            .as_ref()
            .map(|metadata| metadata.video_id.clone());
        let duration = video_id
            .as_deref()
            .and_then(|id| self.tabs.get_video_by_id(id))
            .and_then(|video| video.length.map(u64::from))
            .or(state.duration);
        let actions = video_id.as_deref().map(|video_id| {
            self.progress_tracker.handle_update(
                video_id,
                state.elapsed,
                duration,
                &cause,
                CONFIG.watched_threshold,
            )
        });

        self.playback_state = state;

        if let Some(video_id) = video_id
            && let Some(actions) = actions
        {
            self.apply_progress_actions(&video_id, actions);
        }
    }

    fn apply_progress_actions(&mut self, video_id: &str, actions: ProgressActions) {
        if let Some(save) = actions.previous_save {
            self.persist_progress(&save.video_id, save.position);
        }

        if let Some(position) = actions.position {
            self.tabs.update_video(video_id, |video| {
                video.position = Some(position);
            });
        }

        if let Some(position) = actions.save_position
            && self.persist_progress(video_id, position)
        {
            self.progress_tracker.mark_saved(position);
        }

        if CONFIG.auto_mark_watched && actions.mark_watched {
            self.set_watched(video_id, true);
        }
    }

    fn persist_progress(&mut self, video_id: &str, position: u64) -> bool {
        match database::set_position(&self.conn, video_id, position) {
            Ok(()) => true,
            Err(error) => {
                self.set_error_message(&error.to_string());
                false
            }
        }
    }

    pub fn set_watched(&mut self, video_id: &str, is_watched: bool) {
        self.tabs
            .update_video(video_id, |video| video.watched = is_watched);

        if let Err(e) = database::set_watched(&self.conn, video_id, is_watched) {
            self.set_error_message(&e.to_string());
        }
    }

    pub fn toggle_watched(&mut self) {
        let Some((video_id, watched)) = self
            .get_current_video()
            .map(|video| (video.id().to_owned(), video.watched))
        else {
            return;
        };

        self.set_watched(&video_id, !watched);
    }

    pub fn clear_progress(&mut self) {
        let Some(video_id) = self.get_current_video().map(|video| video.id().to_owned()) else {
            return;
        };

        if let Err(error) = database::clear_position(&self.conn, &video_id) {
            self.set_error_message(&error.to_string());
            return;
        }

        self.progress_tracker.clear(&video_id);
        self.tabs
            .update_video(&video_id, |video| video.position = None);
    }

    pub fn toggle_hide(&mut self) {
        self.hide_videos.toggle(HideVideos::WATCHED);
        self.reload_videos();
    }

    pub fn play_video(&mut self) {
        if let Some(spec) = self.get_current_video_spec() {
            self.dispatch(IoEvent::PlayUsingYtdlp(spec));
        }
    }

    pub fn get_current_video_spec(&self) -> Option<PlaybackSpec> {
        let video = self.get_current_video()?;

        let channel = match video.channel_name.as_deref() {
            Some(channel) => channel,
            None => &self.get_current_channel()?.channel_name,
        };

        Some(PlaybackSpec {
            metadata: VideoMetadata {
                video_id: video.video_id.clone(),
                title: video.title.clone(),
                channel: channel.to_owned(),
            },
            start_position: CONFIG
                .resume_playback
                .then(|| video.resume_position())
                .flatten(),
        })
    }

    pub fn play_audio(&mut self) {
        if let Some(metadata) = self.get_current_video_spec() {
            self.dispatch(IoEvent::FetchFormats(metadata, FormatAction::PlayAudio));
        }
    }

    pub fn play_audio_using_ytdlp(&mut self) {
        if let Some(metadata) = self.get_current_video_spec() {
            self.dispatch(IoEvent::PlayAudioUsingYtdlp(metadata));
        }
    }

    pub fn toggle_playback(&mut self) {
        self.dispatch(IoEvent::TogglePlayback);
    }

    pub fn seek_playback(&mut self, seconds: i32) {
        self.dispatch(IoEvent::SeekPlayback(seconds));
    }

    pub fn adjust_volume(&mut self, value: i8) {
        self.dispatch(IoEvent::AdjustVolume(value));
    }

    pub fn toggle_mute(&mut self) {
        self.dispatch(IoEvent::ToggleMute);
    }

    pub fn stop_playback(&mut self) {
        self.dispatch(IoEvent::StopPlayback);
    }

    pub fn release_video(&mut self) {
        self.dispatch(IoEvent::ReleaseVideo);
    }

    pub fn enter_format_selection(&mut self) {
        if let Some(metadata) = self.get_current_video_spec() {
            self.dispatch(IoEvent::FetchFormats(metadata, FormatAction::Select));
        }
    }

    pub fn play_from_formats(&mut self) {
        if let Some(metadata) = self.get_current_video_spec() {
            self.dispatch(IoEvent::FetchFormats(metadata, FormatAction::PlayVideo));
        }
    }

    pub fn confirm_selected_streams(&mut self) {
        self.input_mode = InputMode::Normal;
        let formats = mem::take(&mut self.stream_formats);
        self.dispatch(IoEvent::PlayFromFormats(Box::new(formats)));
    }

    pub fn copy_url_to_clipboard(&mut self, api: ApiBackend) {
        let url_component = match self.selected {
            Selected::Channels => match self.get_current_channel() {
                Some(current_channel) => {
                    format!("channel/{}", current_channel.channel_id)
                }
                None => return,
            },
            Selected::Videos => match self.get_current_video() {
                Some(current_video) => {
                    format!("watch?v={}", current_video.video_id)
                }
                None => return,
            },
        };

        self.dispatch(IoEvent::CopyLink(url_component, api));
    }

    pub fn copy_url_at_time(&mut self, api: ApiBackend) {
        if self.is_player_active()
            && let Some(metadata) = &self.playback_state.metadata
            && let Some(elapsed) = self.playback_state.elapsed
        {
            let url_component = format!("watch?v={}&t={elapsed}s", metadata.video_id);
            self.dispatch(IoEvent::CopyLink(url_component, api));
        } else {
            self.set_warning_message("No active playback to copy a timestamp from");
        }
    }

    pub fn open_in_browser(&mut self, api: ApiBackend) {
        let url_component = match self.selected {
            Selected::Channels => match self.get_current_channel() {
                Some(current_channel) => {
                    format!("channel/{}", current_channel.channel_id)
                }
                None => return,
            },
            Selected::Videos => match self.get_current_video() {
                Some(current_video) => {
                    format!("watch?v={}", current_video.video_id)
                }
                None => return,
            },
        };

        self.dispatch(IoEvent::OpenInBrowser(url_component, api));
    }

    fn get_videos_of_current_channel(&self) -> Result<TabList> {
        let mut tabs = Vec::with_capacity(3);

        if let Some(channel) = self.get_current_channel() {
            for tab in tabs_to_be_loaded() {
                tabs.push((
                    database::get_videos(&self.conn, &channel.channel_id, tab)?,
                    tab,
                ));
            }
        }

        Ok(tabs)
    }

    fn get_latest_videos(&self) -> Result<Vec<(Vec<VideoListItem>, ChannelTab)>> {
        let selected_tags: Vec<&str> = self
            .tags
            .get_checked_items()
            .iter()
            .map(|tag| tag.as_str())
            .collect();

        let mut tabs = Vec::with_capacity(3);

        for tab in tabs_to_be_loaded() {
            tabs.push((
                database::get_latest_videos(&self.conn, &selected_tags, tab)?,
                tab,
            ));
        }

        Ok(tabs)
    }

    pub fn load_videos(&mut self, preserve_tabs_state: bool) -> bool {
        let previous_video_id = self.get_current_video().map(|video| video.id().to_owned());

        let tabs = match self.mode {
            Mode::Subscriptions => self.get_videos_of_current_channel(),
            Mode::LatestVideos => self.get_latest_videos(),
        };

        match tabs {
            Ok(tabs) => {
                if preserve_tabs_state {
                    self.tabs.update_videos(tabs);
                } else {
                    self.tabs = Tabs::new(tabs);
                }

                for tab in &mut self.tabs.items {
                    let f = (!self.hide_videos.is_empty()).then(|| {
                        if self
                            .hide_videos
                            .contains(HideVideos::WATCHED | HideVideos::MEMBERS_ONLY)
                        {
                            |video: &VideoListItem| !(video.watched || video.members_only)
                        } else if self.hide_videos.contains(HideVideos::WATCHED) {
                            |video: &VideoListItem| !video.watched
                        } else if self.hide_videos.contains(HideVideos::MEMBERS_ONLY) {
                            |video: &VideoListItem| !video.members_only
                        } else {
                            unreachable!()
                        }
                    });

                    tab.videos.update_items(|items| {
                        if let Some(f) = f {
                            items.retain(f);
                        }

                        let mut count = 0;
                        for video in items {
                            if self.new_video_ids.contains(&video.video_id) {
                                video.is_new = true;
                                tab.has_new_video = true;
                                count += 1;
                            }
                            if count == self.new_video_ids.len() {
                                break;
                            }
                        }
                    });
                }
            }
            Err(e) => {
                self.tabs.items.clear();
                self.set_error_message(&e.to_string());
            }
        }

        if self.is_searching() && self.active_search_list().is_none() {
            self.close_search_prompt();
        }

        previous_video_id.as_deref() != self.get_current_video().map(|video| video.id())
    }

    pub fn reload_videos(&mut self) {
        let previous_video_id = self.get_current_video().map(|video| video.id().to_owned());

        let Some(tab) = self.tabs.get_mut_selected() else {
            if self.load_videos(true) {
                self.on_change_video();
            }
            return;
        };
        let current_tab = tab.variant;
        let searching_this_tab = self.search_target == Some(SearchTarget::Videos(current_tab));

        let id_of_current_video = match tab.videos.get_selected() {
            Some(current_video)
                if self.hide_videos.contains(HideVideos::WATCHED) && current_video.watched =>
            {
                // if the currently selected video is watched, jump to the first unwatched video above
                let mut index = tab.videos.selected().unwrap();
                loop {
                    if let Some(i) = index.checked_sub(1) {
                        index = i;
                    } else {
                        break None;
                    }

                    let video = &tab.videos.items()[index];
                    if !video.watched {
                        break Some(video.video_id.clone());
                    }
                }
            }
            Some(current_video) => Some(current_video.video_id.clone()),
            None => None,
        };

        self.load_videos(true);
        self.tabs.select_tab(current_tab);

        if !searching_this_tab {
            let Some(tab) = self.tabs.get_mut_selected() else {
                return;
            };

            match id_of_current_video {
                Some(id) => {
                    // If the video is hidden now, the list has already selected another one.
                    if let Some(video_idx) = tab.videos.find_by_id(&id) {
                        tab.videos.select_with_index(video_idx);
                    }
                }
                None => tab.videos.select_first(),
            }
        }

        if previous_video_id.as_deref() != self.get_current_video().map(|video| video.id()) {
            self.on_change_video();
        }
    }

    pub fn on_change_channel(&mut self) {
        self.load_videos(false);
        self.on_change_video();
    }

    pub fn on_change_video(&mut self) {
        if let Some(emulator) = &self.emulator
            && let Some(video) = self.get_current_video()
        {
            let request = IoEvent::GetThumbnail(emulator.graphics_protocol, video.video_id.clone());

            if matches!(&self.thumbnail, ThumbnailState::Loaded(_)) {
                self.thumbnail_clear_deadline
                    .get_or_insert_with(|| Instant::now() + Duration::from_millis(300));
            }

            self.dispatch(request);
        } else {
            self.thumbnail_clear_deadline = None;
            self.thumbnail = ThumbnailState::Unavailable;
        }
    }

    pub fn set_channel_refresh_state(&mut self, channel_id: &str, refresh_state: RefreshState) {
        let completed = matches!(refresh_state, RefreshState::Completed);
        let now = completed.then(|| crate::utils::now().ok()).flatten();

        self.channels.update_item(channel_id, |channel| {
            channel.refresh_state = refresh_state;

            if completed {
                channel.last_refreshed = now;
            }
        });

        if completed && let Err(e) = database::set_last_refreshed_field(&self.conn, channel_id, now)
        {
            self.set_error_message(&e.to_string());
        }
    }

    pub fn apply_to_focused_list(&mut self, f: impl FnOnce(&mut dyn Selectable)) {
        match self.selected {
            Selected::Channels => {
                let channels = &mut self.channels;
                let prev = channels.selected();

                f(channels);

                if prev != channels.selected() {
                    self.on_change_channel();
                }
            }
            Selected::Videos => {
                if let Some(videos) = self.tabs.selected_videos_mut() {
                    let prev = videos.selected();
                    f(videos);

                    if prev != videos.selected() {
                        self.on_change_video();
                    }
                }
            }
        }
    }

    pub fn select_first(&mut self) {
        self.apply_to_focused_list(|list| list.select_first());
    }

    pub const fn on_left(&mut self) {
        if matches!(self.mode, Mode::Subscriptions) {
            self.selected = Selected::Channels;
        }
    }

    pub const fn on_right(&mut self) {
        if matches!(self.mode, Mode::Subscriptions) {
            self.selected = Selected::Videos;
        }
    }

    pub fn jump_to_channel(&mut self) {
        if self.mode == Mode::LatestVideos
            && let Some(tab) = self.tabs.get_selected()
            && let Some(video) = tab.videos.get_selected()
        {
            let tab = tab.variant;
            let video_id = video.video_id.clone();
            let channel_id = video.channel_id.clone();
            self.mode = Mode::Subscriptions;
            self.selected = Selected::Videos;

            if let Some(index) = self.channels.find_by_id(&channel_id) {
                self.channels.select_with_index(index);
                self.on_change_channel();
                self.tabs.select_tab(tab);

                if let Some(videos) = self.tabs.selected_videos_mut()
                    && let Some(index) = videos.find_by_id(&video_id)
                {
                    videos.select_with_index(index);
                    self.on_change_video();
                }
            }
        }
    }

    pub fn is_footer_active(&self) -> bool {
        matches!(
            self.input_mode,
            InputMode::Search
                | InputMode::Subscribe
                | InputMode::TagCreation
                | InputMode::TagRenaming
        ) || !self.message.is_empty()
    }

    pub fn is_player_active(&self) -> bool {
        matches!(
            self.playback_state.phase,
            PlaybackPhase::Loading | PlaybackPhase::Playing | PlaybackPhase::Paused
        )
    }

    pub const fn toggle_help(&mut self) {
        self.help_window_state.toggle();
    }

    pub fn prompt_for_subscription(&mut self) {
        self.prev_input_mode = self.input_mode;
        self.input_mode = InputMode::Subscribe;
        self.message.clear_message();
        self.input = Input::new("Enter channel id or url: ");
    }

    pub fn subscribe(&mut self) {
        let input = self.input.take_text();
        self.input_mode = InputMode::Normal;
        self.subscribe_to_channel(input);
    }

    pub const fn prompt_for_unsubscribing(&mut self) {
        if matches!(self.mode, Mode::Subscriptions)
            && self.channels.list().state.selected().is_some()
        {
            self.input_mode = InputMode::Confirmation;
        }
    }

    pub fn unsubscribe(&mut self) {
        let list = self.channels.list();

        if let Some(idx) = list.selected() {
            database::delete_channel(&self.conn, &list.items[idx].channel_id).unwrap();
            self.input_mode = InputMode::Normal;
            self.channels.update_items(|items| {
                items.remove(idx);
            });
            self.on_change_channel();
        }
    }

    fn focused_search_target(&self) -> Option<SearchTarget> {
        match self.input_mode {
            InputMode::Normal => match self.selected {
                Selected::Channels => Some(SearchTarget::Channels),
                Selected::Videos => {
                    let tab = self.tabs.get_selected()?.variant;
                    Some(SearchTarget::Videos(tab))
                }
            },
            InputMode::Import => Some(SearchTarget::Import),
            InputMode::Tag => Some(SearchTarget::Tags),
            InputMode::ChannelSelection => Some(SearchTarget::ChannelSelection),
            InputMode::FormatSelection => {
                let selected_list = self.stream_formats.selected_list();
                Some(SearchTarget::Formats(selected_list))
            }
            _ => None,
        }
    }

    fn handle_search_selection_change(&mut self, target: SearchTarget, changed: bool) {
        if !changed {
            return;
        }

        match target {
            SearchTarget::Channels => self.on_change_channel(),
            SearchTarget::Videos(_) => self.on_change_video(),
            _ => {}
        }
    }

    fn start_searching(&mut self, direction: SearchDirection) {
        let Some(target) = self.focused_search_target() else {
            return;
        };

        self.search_target = Some(target);
        self.active_search_list_mut()
            .expect("focused search target must have a list")
            .begin_search(direction);

        self.prev_input_mode = self.input_mode;
        self.input_mode = InputMode::Search;
        self.message.clear_message();

        self.input = Input::new(match direction {
            SearchDirection::Forward => "/",
            SearchDirection::Backward => "?",
        });
    }

    pub fn search_forward(&mut self) {
        self.start_searching(SearchDirection::Forward);
    }

    pub fn search_backward(&mut self) {
        self.start_searching(SearchDirection::Backward);
    }

    fn repeat_last_search_helper(&mut self, opposite: bool) {
        let Some(last) = self.last_search.clone() else {
            return;
        };

        let Some(target) = self.focused_search_target() else {
            return;
        };

        let Some(list) = self.search_list_mut(target) else {
            return;
        };

        let changed = list.repeat_last(&last, opposite);
        let pattern = list.pattern().map(ToOwned::to_owned);
        let has_matches = list.has_matches();
        list.finish_search();

        self.handle_search_selection_change(target, changed);

        if let Some(pattern) = pattern
            && !pattern.is_empty()
            && !has_matches
        {
            self.set_error_message(&format!("Pattern not found: {pattern}"));
        }
    }

    pub fn repeat_last_search(&mut self) {
        self.repeat_last_search_helper(false);
    }

    pub fn repeat_last_search_opposite(&mut self) {
        self.repeat_last_search_helper(true);
    }

    pub fn update_search_after_input(&mut self, change: InputChange) {
        let update = match change {
            InputChange::Append
                if self.active_search_list().is_some_and(|list| {
                    list.pattern().is_some_and(|pattern| !pattern.is_empty())
                }) =>
            {
                SearchUpdate::Filter
            }
            _ => SearchUpdate::Build,
        };

        let pattern = self.input.text().to_owned();
        let target = self.search_target;

        let Some(list) = self.active_search_list_mut() else {
            return;
        };
        let changed = list.set_search_pattern(&pattern, update);

        if let Some(target) = target {
            self.handle_search_selection_change(target, changed);
        }
    }

    pub fn no_search_pattern_match(&self) -> bool {
        self.active_search_list().is_some_and(|list| {
            list.pattern().is_some_and(|pattern| !pattern.is_empty()) && !list.has_matches()
        })
    }

    pub fn complete_search(&mut self) {
        if self.no_search_pattern_match() {
            let pattern = self.input.text();
            self.set_error_message(&format!("Pattern not found: {}", pattern));
        }

        self.last_search = self
            .active_search_list_mut()
            .and_then(SearchList::finish_search);

        self.close_search_prompt();
    }

    fn close_search_prompt(&mut self) {
        self.search_target = None;
        self.input_mode = self.prev_input_mode;
        self.input.clear();
    }

    pub fn abort_search(&mut self) {
        if let Some((target, changed)) = self
            .search_target
            .zip(self.active_search_list_mut().map(SearchList::abort_search))
        {
            self.handle_search_selection_change(target, changed);
        };

        self.close_search_prompt();
    }

    pub const fn is_searching(&self) -> bool {
        matches!(self.input_mode, InputMode::Search)
    }

    pub fn select_channels_to_import(&mut self, path: &Path, format: import::Format) -> Result<()> {
        let mut import_state = match format {
            import::Format::YoutubeCsv => import::YoutubeCsv::import(path),
            import::Format::NewPipe => import::NewPipe::import(path),
        }
        .with_context(|| "Failed to import")?;

        let mut seen_ids = HashSet::new();
        import_state = import_state
            .into_iter()
            .filter(|entry| {
                self.channels.find_by_id(&entry.channel_id).is_none()
                    && seen_ids.insert(entry.channel_id.clone())
            })
            .collect::<Vec<ImportItem>>();

        if import_state.is_empty() {
            self.set_warning_message("Already subscribed to all the channels in the file");
            return Ok(());
        }

        self.import_state = SelectionList::new(import_state, SelectionMode::Multiple, false);
        self.import_state.check_all();

        self.input_mode = InputMode::Import;

        Ok(())
    }

    pub fn confirm_import(&mut self) {
        if self
            .import_state
            .items()
            .iter()
            .any(|item| item.is_being_imported())
        {
            self.set_warning_message("The channels are already being imported");
            return;
        }

        self.import_state
            .update_items(|items| items.retain(|entry| entry.checked));

        if self.import_state.items().is_empty() {
            self.input_mode = InputMode::Normal;
            return;
        }

        self.import_channels();
    }

    /// Subscribes to an imported channel. Removes it from the import list, or marks it
    /// as failed there if it couldn't be added. Returns whether it was added.
    pub fn finish_channel_import(&mut self, channel_id: &str, channel_feed: ChannelFeed) -> bool {
        let added = self.add_channel(channel_feed);

        let import_state = if added {
            RefreshState::Completed
        } else {
            RefreshState::Failed
        };
        self.set_channel_import_state(channel_id, import_state);

        added
    }

    /// Updates the state of a channel in the import list. Completed channels are
    /// removed from the list.
    pub fn set_channel_import_state(&mut self, channel_id: &str, state: RefreshState) {
        let idx = self.import_state.find_by_id(channel_id).unwrap();

        self.import_state.update_items(|items| {
            items[idx].sub_state = state;

            if matches!(state, RefreshState::Completed) {
                items.remove(idx);
            }
        });
    }

    pub fn export_subscriptions(&self, path: &Path, format: import::Format) -> Result<()> {
        match format {
            import::Format::YoutubeCsv => import::YoutubeCsv::export(self.channels.items(), path),
            import::Format::NewPipe => import::NewPipe::export(self.channels.items(), path),
        }
    }

    fn dispatch(&mut self, action: IoEvent) {
        if let Err(e) = self.io_tx.send(action) {
            self.set_error_message(&format!("Error from dispatch: {e}"));
        }
    }

    pub fn subscribe_to_channel(&mut self, input: String) {
        self.set_message("Resolving channel id");
        self.dispatch(IoEvent::SubscribeToChannel(input));
    }

    pub fn import_channels(&mut self) {
        let mut ids = Vec::new();

        self.import_state.update_each(|channel| {
            channel.sub_state = RefreshState::ToBeRefreshed;
            ids.push(channel.id().to_owned());
        });

        self.dispatch(IoEvent::ImportChannels(ids));
    }

    fn get_channels_for_refreshing(&mut self, filter_failed: bool) -> Vec<String> {
        let mut ids = Vec::new();

        self.channels.update_each(|channel| {
            let should_refresh = if filter_failed {
                matches!(channel.refresh_state, RefreshState::Failed)
            } else {
                !channel.is_being_refreshed() && !matches!(
                    channel.last_refreshed,
                    Some(time) if utils::time_passed(time).is_ok_and(|t| t < CONFIG.refresh_threshold)
                )
            };

            if should_refresh {
                channel.set_to_be_refreshed();
                ids.push(channel.id().to_owned());
            }
        });

        ids
    }

    pub fn refresh_channel(&mut self) {
        let Some(current_channel) = self.get_current_channel() else {
            return;
        };

        if current_channel.is_being_refreshed() {
            self.set_warning_message("The channel is already being refreshed");
            return;
        }

        let channel_id = current_channel.channel_id.clone();
        self.channels
            .update_item(&channel_id, Channel::set_to_be_refreshed);
        self.dispatch(IoEvent::RefreshChannels(vec![channel_id]));
    }

    pub fn refresh_channels(&mut self) {
        if self.channels.items().is_empty() {
            return;
        }

        let ids = self.get_channels_for_refreshing(false);

        if !ids.is_empty() {
            self.dispatch(IoEvent::RefreshChannels(ids));
        } else if self
            .channels
            .items()
            .iter()
            .any(Channel::is_being_refreshed)
        {
            self.set_warning_message("The channels are already being refreshed");
        } else {
            self.set_warning_message("All the channels have been recently refreshed");
        }
    }

    pub fn refresh_failed_channels(&mut self) {
        if self.channels.items().is_empty() {
            return;
        }

        let ids = self.get_channels_for_refreshing(true);

        if ids.is_empty() {
            self.set_warning_message("There are no channels to retry refreshing");
        } else {
            self.dispatch(IoEvent::RefreshChannels(ids));
        }
    }

    pub fn set_message(&mut self, message: &str) {
        self.message.set_message(message);
    }

    pub fn set_message_with_default_duration(&mut self, message: &str) {
        const DEFAULT_DURATION: u64 = 5;
        self.set_message(message);
        self.clear_message_after_duration(DEFAULT_DURATION);
    }

    pub fn set_error_message(&mut self, message: &str) {
        const DEFAULT_DURATION: u64 = 5;
        self.message.set_error_message(message);
        self.clear_message_after_duration(DEFAULT_DURATION);
    }

    pub fn set_warning_message(&mut self, message: &str) {
        const DEFAULT_DURATION: u64 = 5;
        self.message.set_warning_message(message);
        self.clear_message_after_duration(DEFAULT_DURATION);
    }

    pub fn clear_message_after_duration(&mut self, duration_seconds: u64) {
        self.dispatch(IoEvent::ClearMessage(
            self.message.clone_token(),
            duration_seconds,
        ));
    }

    pub const fn toggle_tag_selection(&mut self) {
        if matches!(self.input_mode, InputMode::Tag) {
            self.input_mode = InputMode::Normal;
        } else {
            self.input_mode = InputMode::Tag;
        }
    }

    pub fn enter_tag_creation(&mut self) {
        self.prev_input_mode = self.input_mode;
        self.input_mode = InputMode::TagCreation;
        self.message.clear_message();
        self.input = Input::new("Tag name: ");
    }

    pub fn enter_tag_renaming(&mut self) {
        if let Some(tag) = self.tags.get_selected() {
            let mut input = Input::new("Tag name: ");
            input.set_text(&tag.item);
            self.prev_input_mode = self.input_mode;
            self.input_mode = InputMode::TagRenaming;
            self.message.clear_message();
            self.input = input;
        }
    }

    pub fn enter_channel_selection(&mut self) {
        if let Some(selected_tag) = &self.tags.get_selected() {
            self.input_mode = InputMode::ChannelSelection;

            let mut all_channels = SelectionList::new(
                database::get_channels(&self.conn, &[]).unwrap(),
                SelectionMode::Multiple,
                false,
            );

            let selected_channels = database::get_channels(&self.conn, &[selected_tag]).unwrap();

            for channel in selected_channels {
                all_channels.update_item(&channel.channel_id, |channel| channel.checked = true);
            }

            self.channel_selection = all_channels;
        }
    }

    pub fn update_tag(&mut self) {
        let selected_channels: Vec<String> = self
            .channel_selection
            .get_checked_items()
            .into_iter()
            .map(|channel| channel.channel_id.clone())
            .collect();

        database::update_channels_of_tag(
            &self.conn,
            self.tags.get_selected().unwrap(),
            &selected_channels,
        )
        .unwrap();

        self.reload_channels();

        self.input_mode = InputMode::Tag;
    }

    pub fn create_tag(&mut self) {
        if let Err(e) = database::create_tag(&self.conn, self.input.text()) {
            self.set_error_message(&e.to_string());
        } else {
            let tag = SelectionItem::new(self.input.text().to_owned());
            self.tags.update_items(|items| items.push(tag));
        }

        self.input_mode = InputMode::Tag;
        self.input.clear();
    }

    pub fn rename_selected_tag(&mut self) {
        let input = self.input.text().to_owned();

        if let Some(idx) = self.tags.selected() {
            if let Err(e) =
                database::rename_tag(&self.conn, self.tags.items()[idx].as_str(), &input)
            {
                self.set_error_message(&e.to_string());
            } else {
                self.tags
                    .update_item_at(idx, |tag| input.clone_into(&mut tag.item));
            }
        }

        self.input_mode = InputMode::Tag;
        self.input.clear();
    }

    pub fn delete_selected_tag(&mut self) {
        if let Some(idx) = self.tags.selected() {
            if let Err(e) = database::delete_tag(&self.conn, &self.tags.items()[idx].item) {
                self.set_error_message(&e.to_string());
                return;
            }

            let mut was_checked = false;

            self.tags
                .update_items(|items| was_checked = items.remove(idx).checked);

            if was_checked {
                self.reload_channels();
            }
        }
    }

    pub fn switch_api(&mut self) {
        self.dispatch(IoEvent::SwitchApi);
    }
}

/// How a channel's saved videos changed. When its tabs changed in different ways,
/// the greatest one counts.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum VideosChange {
    None,
    Updated,
    Added,
}

#[derive(Default)]
pub enum Selected {
    #[default]
    Channels,
    Videos,
}

#[derive(PartialEq, Eq, Clone, Debug, Default, Deserialize)]
#[serde(rename_all(deserialize = "snake_case"))]
pub enum Mode {
    #[default]
    #[serde(alias = "subs")]
    Subscriptions,
    LatestVideos,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchTarget {
    Channels,
    Videos(ChannelTab),
    Import,
    Tags,
    ChannelSelection,
    Formats(FormatList),
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all(deserialize = "lowercase"))]
pub enum VideoPlayer {
    Mpv,
    Vlc,
}

type TabList = Vec<(Vec<VideoListItem>, ChannelTab)>;

pub struct Tab {
    pub variant: ChannelTab,
    pub videos: SearchableList<VideoListItem, TableState>,
    pub has_new_video: bool,
}

impl Tab {
    pub fn new(variant: ChannelTab, videos: Vec<VideoListItem>) -> Self {
        Self {
            variant,
            videos: SearchableList::with_items(videos),
            has_new_video: false,
        }
    }
}

#[derive(Default)]
pub struct Tabs(StatefulList<Tab, ListState>);

impl Tabs {
    pub fn new(tabs: TabList) -> Self {
        Self(StatefulList::with_items(
            tabs.into_iter()
                .filter(|(videos, _)| !videos.is_empty())
                .map(|(videos, variant)| Tab::new(variant, videos))
                .collect(),
        ))
    }

    pub fn update_videos(&mut self, tabs: TabList) {
        let selected_variant = self.get_selected().map(|tab| tab.variant);
        let mut old_tabs = mem::take(&mut self.items);

        for (videos, variant) in tabs.into_iter().filter(|(v, _)| !v.is_empty()) {
            let tab = match old_tabs.iter().position(|tab| tab.variant == variant) {
                Some(index) => {
                    let mut tab = old_tabs.remove(index);
                    tab.videos.replace_items(videos);
                    tab
                }
                None => Tab::new(variant, videos),
            };

            self.items.push(tab);
        }

        if let Some(selected_variant) = selected_variant
            && let Some(index) = self
                .items
                .iter()
                .position(|tab| tab.variant == selected_variant)
        {
            self.state.select(Some(index));
        } else {
            self.select_first();
        }
    }

    fn selected_videos_mut(&mut self) -> Option<&mut SearchableList<VideoListItem, TableState>> {
        self.get_mut_selected().map(|tab| &mut tab.videos)
    }

    fn select_tab(&mut self, tab: ChannelTab) {
        let idx = self.items.iter().position(|item| item.variant == tab);

        if idx.is_some() {
            self.state.select(idx);
        }
    }

    fn videos_for_tab(
        &self,
        variant: ChannelTab,
    ) -> Option<&SearchableList<VideoListItem, TableState>> {
        self.items
            .iter()
            .find(|tab| tab.variant == variant)
            .map(|tab| &tab.videos)
    }

    fn videos_for_tab_mut(
        &mut self,
        variant: ChannelTab,
    ) -> Option<&mut SearchableList<VideoListItem, TableState>> {
        self.items
            .iter_mut()
            .find(|tab| tab.variant == variant)
            .map(|tab| &mut tab.videos)
    }

    pub fn get_video_by_id(&self, video_id: &str) -> Option<&VideoListItem> {
        self.items.iter().find_map(|tab| {
            tab.videos
                .list()
                .items
                .iter()
                .find(|video| video.video_id == video_id)
        })
    }

    fn update_video(&mut self, video_id: &str, edit: impl FnOnce(&mut VideoListItem)) {
        for tab in &mut self.items {
            if let Some(index) = tab.videos.find_by_id(video_id) {
                tab.videos.update_item_at(index, edit);
                return;
            }
        }
    }

    pub fn get_selected_video(&self) -> Option<&VideoListItem> {
        self.get_selected()
            .and_then(|tab| tab.videos.list().get_selected())
    }
}

impl Deref for Tabs {
    type Target = StatefulList<Tab, ListState>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Tabs {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[cfg(test)]
mod tests {
    use super::App;
    use crate::{
        IoEvent,
        api::ChannelFeed,
        channel::{Channel, ChannelTab, HideVideos, RefreshState},
        client::ClientRequest,
        database, handle_event, import,
        list::ListItem,
        video::{FetchedVideo, Video},
    };
    use anyhow::Result;
    use std::{fs, path::Path};
    use tempfile::tempdir;
    use tokio::sync::{
        mpsc::{self, UnboundedReceiver},
        oneshot,
    };

    const CHANNEL_ID: &str = "test-channel";

    fn test_app() -> Result<(App, UnboundedReceiver<IoEvent>)> {
        let (io_tx, io_rx) = mpsc::unbounded_channel();
        let conn = database::open_db(Path::new(":memory:"))?;

        Ok((App::with_connection(conn, io_tx), io_rx))
    }

    fn test_video(video_id: &str) -> FetchedVideo {
        FetchedVideo {
            video: Video {
                video_id: video_id.to_owned(),
                title: String::new(),
                published: 0,
                length: None,
                members_only: false,
            },
            published_text: None,
        }
    }

    /// A feed of the test channel with these videos in the Videos tab.
    fn test_feed(videos: Vec<FetchedVideo>) -> ChannelFeed {
        ChannelFeed {
            channel_title: Some("Test".to_owned()),
            channel_id: Some(CHANNEL_ID.to_owned()),
            videos,
            ..Default::default()
        }
    }

    /// A feed with one video in each tab, named after the tab.
    fn test_feed_with_all_tabs() -> ChannelFeed {
        ChannelFeed {
            shorts: vec![test_video("short")],
            live_streams: vec![test_video("stream")],
            ..test_feed(vec![test_video("video")])
        }
    }

    fn is_saved(app: &App, tab: ChannelTab) -> Result<bool> {
        Ok(!database::get_videos(&app.conn, CHANNEL_ID, tab)?.is_empty())
    }

    fn saved_refresh_time(app: &App) -> Result<Option<u64>> {
        Ok(database::get_channels(&app.conn, &[])?[0].last_refreshed)
    }

    /// Fills the import list from a file with these channels.
    fn select_channels_to_import(app: &mut App, channel_ids: &[&str]) -> Result<()> {
        let directory = tempdir()?;
        let path = directory.path().join("subscriptions.csv");
        let rows = channel_ids.iter().map(|id| format!("{id},,{id}\n"));
        let header = "Channel Id,Channel Url,Channel Title\n".to_owned();
        fs::write(&path, header + &rows.collect::<String>())?;

        app.select_channels_to_import(&path, import::Format::YoutubeCsv)
    }

    #[test]
    fn a_video_stays_selected_when_the_selected_one_gets_hidden() -> Result<()> {
        let (mut app, _io_rx) = test_app()?;
        app.hide_videos = HideVideos::MEMBERS_ONLY;

        let feed = test_feed(vec![test_video("a"), test_video("b")]);
        handle_event(ClientRequest::AddChannel(feed), &mut app);
        assert_eq!(app.get_current_video().map(ListItem::id), Some("a"));

        let mut hidden_video = test_video("a");
        hidden_video.video.members_only = true;
        let feed = test_feed(vec![test_video("new"), hidden_video, test_video("b")]);
        handle_event(ClientRequest::UpdateChannel(feed), &mut app);

        assert!(app.get_current_video().is_some());

        Ok(())
    }

    #[test]
    fn changes_in_the_current_view_are_shown() -> Result<()> {
        let (mut app, _io_rx) = test_app()?;
        let feed_of_other_channel = |video_id| ChannelFeed {
            channel_id: Some("other-channel".to_owned()),
            ..test_feed(vec![test_video(video_id)])
        };

        let feed = test_feed(vec![test_video("a")]);
        handle_event(ClientRequest::AddChannel(feed), &mut app);
        let feed = test_feed(vec![test_video("b"), test_video("a")]);
        handle_event(ClientRequest::UpdateChannel(feed), &mut app);
        assert!(app.tabs.get_video_by_id("b").is_some());

        let feed = feed_of_other_channel("c");
        handle_event(ClientRequest::AddChannel(feed), &mut app);
        app.set_mode_latest_videos();
        let feed = feed_of_other_channel("d");
        handle_event(ClientRequest::UpdateChannel(feed), &mut app);
        assert!(app.tabs.get_video_by_id("d").is_some());

        let title = "Corrected title".to_owned();
        handle_event(ClientRequest::UpdateTitle("d".to_owned(), title), &mut app);
        let video = app.tabs.get_video_by_id("d").unwrap();
        assert_eq!(video.title, "Corrected title");

        Ok(())
    }

    #[test]
    fn channels_are_refreshed_only_when_all_their_videos_are_saved() -> Result<()> {
        let (mut app, mut io_rx) = test_app()?;
        let is_failed =
            |app: &App| matches!(app.channels.items()[0].refresh_state, RefreshState::Failed);

        app.conn.execute_batch(
            "
            CREATE TRIGGER reject_shorts BEFORE INSERT ON videos WHEN NEW.video_id = 'short'
            BEGIN SELECT RAISE(ABORT, 'rejected'); END
            ",
        )?;

        handle_event(
            ClientRequest::AddChannel(test_feed_with_all_tabs()),
            &mut app,
        );
        assert!(is_failed(&app));
        assert_eq!(saved_refresh_time(&app)?, None);
        assert!(is_saved(&app, ChannelTab::Videos)?);
        assert!(!is_saved(&app, ChannelTab::Shorts)?);
        assert!(is_saved(&app, ChannelTab::Streams)?);

        let finish_refresh = |app: &mut App| {
            let (saved, mut reply) = oneshot::channel();
            let request = ClientRequest::FinishChannelRefresh {
                channel_id: CHANNEL_ID.to_owned(),
                feed: test_feed_with_all_tabs(),
                saved,
            };
            handle_event(request, app);
            reply.try_recv()
        };

        assert!(!finish_refresh(&mut app)?);
        assert!(is_failed(&app));
        assert_eq!(saved_refresh_time(&app)?, None);

        app.conn.execute_batch("DROP TRIGGER reject_shorts")?;

        // Loading more videos doesn't refresh the channel, so it still has to be
        // retried.
        handle_event(
            ClientRequest::UpdateChannel(test_feed_with_all_tabs()),
            &mut app,
        );
        app.refresh_failed_channels();
        let mut requests = std::iter::from_fn(|| io_rx.try_recv().ok());
        assert!(requests.any(
            |request| matches!(request, IoEvent::RefreshChannels(ids) if ids == [CHANNEL_ID])
        ));

        assert!(finish_refresh(&mut app)?);
        assert!(!is_failed(&app));
        assert!(saved_refresh_time(&app)?.is_some());

        Ok(())
    }

    #[test]
    fn running_imports_are_not_started_again() -> Result<()> {
        let (mut app, mut io_rx) = test_app()?;
        let mut requested_ids = || {
            std::iter::from_fn(|| io_rx.try_recv().ok())
                .filter_map(|request| match request {
                    IoEvent::ImportChannels(ids) => Some(ids),
                    _ => None,
                })
                .flatten()
                .collect::<Vec<_>>()
        };
        let set_state = |app: &mut App, channel_id: &str, state| {
            handle_event(
                ClientRequest::SetImportState(channel_id.to_owned(), state),
                app,
            );
        };

        select_channels_to_import(&mut app, &["a", "b"])?;
        app.confirm_import();
        assert_eq!(requested_ids(), ["a", "b"]);

        // "b" is still waiting.
        set_state(&mut app, "a", RefreshState::Completed);
        app.confirm_import();
        assert!(requested_ids().is_empty());

        set_state(&mut app, "b", RefreshState::Refreshing);
        app.confirm_import();
        assert!(requested_ids().is_empty());

        set_state(&mut app, "b", RefreshState::Failed);
        handle_event(ClientRequest::FinalizeImport(false), &mut app);
        app.confirm_import();
        assert_eq!(requested_ids(), ["b"]);

        Ok(())
    }

    #[test]
    fn imported_channels_stay_in_the_list_until_they_are_added() -> Result<()> {
        let (mut app, _io_rx) = test_app()?;
        let listed_ids = |app: &App| {
            app.import_state
                .items()
                .iter()
                .map(|item| item.channel_id.clone())
                .collect::<Vec<_>>()
        };

        select_channels_to_import(&mut app, &["good", "bad", "good"])?;
        assert_eq!(listed_ids(&app), ["good", "bad"]);

        app.conn.execute_batch(
            "
            CREATE TRIGGER reject_bad BEFORE INSERT ON channels WHEN NEW.channel_id = 'bad'
            BEGIN SELECT RAISE(ABORT, 'rejected'); END
            ",
        )?;

        for (channel_id, expected) in [("good", true), ("bad", false)] {
            let (added, mut reply) = oneshot::channel();
            let request = ClientRequest::FinishChannelImport {
                channel_id: channel_id.to_owned(),
                feed: ChannelFeed::new(channel_id).channel_title(Some("Test".to_owned())),
                added,
            };
            handle_event(request, &mut app);
            assert_eq!(reply.try_recv()?, expected);
        }

        assert_eq!(listed_ids(&app), ["bad"]);

        Ok(())
    }

    #[test]
    fn channels_being_refreshed_are_not_refreshed_again() -> Result<()> {
        let (mut app, mut io_rx) = test_app()?;
        let mut requested_ids = || {
            std::iter::from_fn(|| io_rx.try_recv().ok())
                .filter_map(|request| match request {
                    IoEvent::RefreshChannels(ids) => Some(ids),
                    _ => None,
                })
                .flatten()
                .collect::<Vec<_>>()
        };
        let set_state = |app: &mut App, channel_id: &str, state| {
            handle_event(
                ClientRequest::SetRefreshState(channel_id.to_owned(), state),
                app,
            );
        };

        for id in ["a", "b"] {
            let channel = Channel::new(id.to_owned(), id.to_owned(), None);
            database::create_channel(&app.conn, &channel)?;
        }
        app.load_channels();

        app.refresh_channel();
        assert_eq!(requested_ids(), ["a"]);

        // "a" is still waiting.
        app.refresh_channels();
        assert_eq!(requested_ids(), ["b"]);

        set_state(&mut app, "a", RefreshState::Refreshing);
        app.refresh_channel();
        app.refresh_channels();
        assert!(requested_ids().is_empty());

        set_state(&mut app, "a", RefreshState::Failed);
        app.refresh_failed_channels();
        app.refresh_failed_channels();
        assert_eq!(requested_ids(), ["a"]);

        Ok(())
    }
}
