use super::{ClientRequest, TX};
use crate::{
    CONFIG,
    api::{Api, local::Local},
    channel::{ChannelTab, RefreshState},
    emit_msg,
};
use anyhow::Result;
use futures_util::{Stream, StreamExt, future::try_join_all, stream};
use std::{collections::HashSet, pin::pin, sync::Arc, time::Instant};
use tokio::sync::{OwnedSemaphorePermit, oneshot};

pub async fn subscribe_to_channel(mut instance: Box<dyn Api>, input: String) -> Result<()> {
    let res = instance.resolve_channel_id(&input).await;

    let channel_id = match res {
        Ok(id) => id,
        Err(e) => {
            emit_msg!(error, format!("Failed to subscribe: {e}"));
            return Ok(());
        }
    };

    let (tx, rx) = oneshot::channel();
    TX.send(ClientRequest::CheckChannel(channel_id.clone(), tx))?;

    if rx.await? {
        emit_msg!(warning, "Already subscribed to the channel");
        return Ok(());
    }

    emit_msg!(perm, "Subscribing to channel");

    let channel_feed = instance.get_videos_for_the_first_time(&channel_id).await;

    match channel_feed {
        Ok(channel_feed) if channel_feed.channel_title.is_some() => {
            emit_msg!();
            TX.send(ClientRequest::AddChannel(channel_feed))?;
        }
        Err(e) => emit_msg!(error, format!("Failed to subscribe: {e}")),
        _ => emit_msg!(
            error,
            String::from("Failed to subscribe: no channel title present")
        ),
    }

    Ok(())
}

/// Yields the channels in order, each once the limit of the API allows fetching it.
/// The permit has to be held until the channel is fetched.
fn wait_for_permits(
    instance: &dyn Api,
    channel_ids: Vec<String>,
) -> impl Stream<Item = (String, OwnedSemaphorePermit)> + use<> {
    let permits = instance.channel_permits();

    stream::iter(channel_ids).then(move |id| {
        let permits = Arc::clone(&permits);
        async move { (id, permits.acquire_owned().await.unwrap()) }
    })
}

pub async fn import_channels(instance: Box<dyn Api>, channel_ids: Vec<String>) -> Result<()> {
    let start = Instant::now();
    let (mut fetched, total) = (0, channel_ids.len());

    emit_msg!(perm, format!("Subscribing to channels: {fetched}/{total}"));

    let streams = wait_for_permits(&*instance, channel_ids).map(|(id, permit)| {
        let mut instance = dyn_clone::clone_box(&*instance);

        TX.send(ClientRequest::SetImportState(
            id.clone(),
            RefreshState::Refreshing,
        ))
        .unwrap();

        tokio::spawn(async move {
            let _permit = permit;
            let feed = if total > CONFIG.rss_threshold {
                instance.get_rss_feed_of_channel(&id)
            } else {
                instance.get_videos_for_the_first_time(&id)
            };

            (feed.await, id)
        })
    });

    // The permits already limit how many channels are fetched at the same time.
    let mut buffered = pin!(streams.buffer_unordered(usize::MAX));
    let mut additions = Vec::with_capacity(total);

    while let Some(Ok((feed, id))) = buffered.next().await {
        match feed {
            Ok(feed) if feed.channel_title.is_some() => {
                let (tx, rx) = oneshot::channel();
                TX.send(ClientRequest::FinishChannelImport {
                    channel_id: id,
                    feed,
                    added: tx,
                })?;
                additions.push(rx);
                fetched += 1;
                emit_msg!(perm, format!("Subscribing to channels: {fetched}/{total}"));
            }
            _ => TX.send(ClientRequest::SetImportState(id, RefreshState::Failed))?,
        }
    }

    // Waiting for the additions only now lets the remaining channels be fetched in the
    // meantime.
    let additions = try_join_all(additions).await?;
    let count = additions.into_iter().filter(|added| *added).count();

    let elapsed = start.elapsed().as_secs_f64();

    match count {
        0 => emit_msg!(error, "Failed to subscribe to channels"),
        count => emit_msg!(format!(
            "Subscribed to {count} out of {total} channels in {elapsed:.2}s"
        )),
    }

    TX.send(ClientRequest::FinalizeImport(count == total))?;

    Ok(())
}

pub async fn refresh_channels(instance: Box<dyn Api>, channel_ids: Vec<String>) -> Result<()> {
    let start = Instant::now();
    let (mut fetched, total) = (0, channel_ids.len());

    if total == 1 {
        emit_msg!(perm, "Refreshing channel");
    } else {
        emit_msg!(perm, format!("Refreshing channels: {fetched}/{total}"));
    }

    let streams = wait_for_permits(&*instance, channel_ids).map(|(id, permit)| {
        let mut instance = dyn_clone::clone_box(&*instance);

        TX.send(ClientRequest::SetRefreshState(
            id.clone(),
            RefreshState::Refreshing,
        ))
        .unwrap();

        tokio::spawn(async move {
            let _permit = permit;
            let feed = if total > CONFIG.rss_threshold {
                instance.get_rss_feed_of_channel(&id)
            } else {
                instance.get_videos_of_channel(&id)
            };

            (feed.await, id)
        })
    });

    // The permits already limit how many channels are fetched at the same time.
    let mut buffered = pin!(streams.buffer_unordered(usize::MAX));
    let mut saves = Vec::with_capacity(total);

    while let Some(Ok((feed, id))) = buffered.next().await {
        match feed {
            Ok(feed) => {
                let (tx, rx) = oneshot::channel();
                TX.send(ClientRequest::FinishChannelRefresh {
                    channel_id: id,
                    feed,
                    saved: tx,
                })?;
                saves.push(rx);
                fetched += 1;
                emit_msg!(perm, format!("Refreshing channels: {fetched}/{total}"));
            }
            Err(_) => TX.send(ClientRequest::SetRefreshState(id, RefreshState::Failed))?,
        }
    }

    // Waiting for the saves only now lets the remaining channels be fetched in the
    // meantime.
    let saves = try_join_all(saves).await?;
    let count = saves.into_iter().filter(|saved| *saved).count();

    TX.send(ClientRequest::RefreshFinished {
        start,
        count,
        total,
    })?;

    Ok(())
}

pub async fn get_more_videos(
    mut instance: Box<dyn Api>,
    id: &str,
    tab: ChannelTab,
    present: HashSet<String>,
    get_all: bool,
) -> Result<()> {
    let start = Instant::now();

    match instance.get_more_videos(id, tab, &present, get_all).await {
        Ok(feed) => {
            if feed.get_videos(tab).is_empty() {
                emit_msg!(warning, "There are no videos to load");
            } else {
                let elapsed = start.elapsed().as_secs_f64();
                let new_count = feed
                    .get_videos(tab)
                    .iter()
                    .filter(|v| !present.contains(&v.video_id))
                    .count();

                let video_label = if new_count == 1 { "video" } else { "videos" };
                emit_msg!(format!(
                    "Loaded {new_count} more {video_label} in {elapsed:.2}s"
                ));

                TX.send(ClientRequest::UpdateChannel(feed))?;
            }
        }
        Err(e) => emit_msg!(error, &e.to_string()),
    }

    Ok(())
}

pub async fn get_video_title(local: Local, video_id: &str) -> Result<()> {
    let title = local.get_original_title(video_id).await?;
    TX.send(ClientRequest::UpdateTitle(video_id.to_owned(), title))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        api::{ChannelFeed, VideoInfo},
        stream_formats::Formats,
    };
    use anyhow::bail;
    use async_trait::async_trait;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    use tokio::sync::{Semaphore, mpsc};

    /// Counts how many channels are fetched at the same time.
    #[derive(Clone)]
    struct FakeApi {
        permits: Arc<Semaphore>,
        running: Arc<AtomicUsize>,
        most_running: Arc<AtomicUsize>,
    }

    impl FakeApi {
        async fn fetch_channel(&self) -> Result<ChannelFeed> {
            let running = self.running.fetch_add(1, Ordering::Relaxed) + 1;
            self.most_running.fetch_max(running, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(1)).await;
            self.running.fetch_sub(1, Ordering::Relaxed);

            bail!("there is nothing to fetch")
        }
    }

    #[async_trait]
    impl Api for FakeApi {
        fn channel_permits(&self) -> Arc<Semaphore> {
            Arc::clone(&self.permits)
        }

        async fn get_videos_for_the_first_time(&mut self, _: &str) -> Result<ChannelFeed> {
            self.fetch_channel().await
        }

        async fn get_videos_of_channel(&mut self, _: &str) -> Result<ChannelFeed> {
            self.fetch_channel().await
        }

        async fn get_rss_feed_of_channel(&self, _: &str) -> Result<ChannelFeed> {
            unimplemented!()
        }

        async fn resolve_url(&self, _: &str) -> Result<String> {
            unimplemented!()
        }

        async fn get_more_videos(
            &mut self,
            _: &str,
            _: ChannelTab,
            _: &HashSet<String>,
            _: bool,
        ) -> Result<ChannelFeed> {
            unimplemented!()
        }

        async fn get_video_formats(&self, _: &str) -> Result<VideoInfo> {
            unimplemented!()
        }

        async fn get_caption_paths(&self, _: &Formats) -> Vec<String> {
            unimplemented!()
        }

        async fn get_thumbnail(&self, _: &str) -> Result<Vec<u8>> {
            unimplemented!()
        }
    }

    #[tokio::test]
    async fn overlapping_refreshes_and_imports_share_the_limit() -> Result<()> {
        let (tx, _rx) = mpsc::unbounded_channel();
        TX.init(tx);

        let api = FakeApi {
            permits: Arc::new(Semaphore::new(2)),
            running: Arc::default(),
            most_running: Arc::default(),
        };
        let channel_ids = vec![String::new(); 3];

        tokio::try_join!(
            refresh_channels(Box::new(api.clone()), channel_ids.clone()),
            refresh_channels(Box::new(api.clone()), channel_ids.clone()),
            import_channels(Box::new(api.clone()), channel_ids),
        )?;

        assert_eq!(api.most_running.load(Ordering::Relaxed), 2);

        Ok(())
    }
}
