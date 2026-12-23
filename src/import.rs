use crate::{
    channel::{Channel, RefreshState},
    list::ListItem,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fmt::Display,
    fs::File,
    io::{self, BufReader},
    path::Path,
};

#[derive(Clone, Copy)]
pub enum Format {
    YoutubeCsv,
    NewPipe,
}

impl From<&str> for Format {
    fn from(format: &str) -> Self {
        match format {
            "newpipe" => Self::NewPipe,
            _ => Self::YoutubeCsv,
        }
    }
}

pub trait Import {
    fn channel_id(&self) -> String;
    fn channel_title(&self) -> String;
}

#[derive(Deserialize, Serialize)]
pub struct YoutubeCsv {
    #[serde(rename = "Channel Id")]
    pub channel_id: String,
    #[serde(rename = "Channel Url")]
    channel_url: String,
    #[serde(rename = "Channel Title")]
    pub channel_title: String,
}

impl YoutubeCsv {
    pub fn import(path: &Path) -> Result<Vec<ImportItem>> {
        let file = File::open(path)?;
        Self::read_subscriptions(file)
    }

    fn read_subscriptions<R: io::Read>(reader: R) -> Result<Vec<ImportItem>> {
        let mut rdr = csv::ReaderBuilder::new()
            .has_headers(false)
            .from_reader(reader);

        let mut subscriptions = Vec::new();
        let mut records = rdr.records();

        // skip localized header row
        records.next();

        for record in records {
            let sub: Self = record?.deserialize(None)?;
            subscriptions.push(sub);
        }

        Ok(subscriptions.into_iter().map(ImportItem::from).collect())
    }

    pub fn export(channels: &[Channel], path: &Path) -> Result<()> {
        let file = File::create(path)?;
        let mut wtr = csv::Writer::from_writer(file);

        for channel in channels {
            wtr.serialize(Self {
                channel_id: channel.channel_id.clone(),
                channel_url: format!("http://www.youtube.com/channel/{}", channel.channel_id),
                channel_title: channel.channel_name.clone(),
            })?;
        }

        wtr.flush()?;

        Ok(())
    }
}

impl Import for YoutubeCsv {
    fn channel_id(&self) -> String {
        self.channel_id.clone()
    }

    fn channel_title(&self) -> String {
        self.channel_title.clone()
    }
}

#[derive(Deserialize, Serialize, Clone)]
pub struct NewPipeInner {
    service_id: u64,
    pub url: String,
    pub name: String,
}

impl NewPipeInner {
    fn new(channel: &Channel) -> Self {
        Self {
            service_id: 0,
            url: format!("http://www.youtube.com/channel/{}", channel.channel_id),
            name: channel.channel_name.clone(),
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct NewPipe {
    pub subscriptions: Vec<NewPipeInner>,
}

impl NewPipe {
    const fn new(subscriptions: Vec<NewPipeInner>) -> Self {
        Self { subscriptions }
    }

    pub fn import(path: &Path) -> Result<Vec<ImportItem>> {
        let file = File::open(path)?;
        Self::read_subscriptions(file)
    }

    fn read_subscriptions<R: io::Read>(rdr: R) -> Result<Vec<ImportItem>> {
        let rdr = BufReader::new(rdr);

        let newpipe: Self = serde_json::from_reader(rdr)?;

        Ok(newpipe
            .subscriptions
            .into_iter()
            .map(ImportItem::from)
            .collect())
    }

    pub fn export(channels: &[Channel], path: &Path) -> Result<()> {
        let file = File::create(path)?;

        let subs = channels.iter().map(NewPipeInner::new).collect();

        let newpipe = Self::new(subs);

        Ok(serde_json::to_writer(file, &newpipe)?)
    }
}

impl Import for NewPipeInner {
    fn channel_id(&self) -> String {
        self.url
            .rsplit_once('/')
            .map(|(_, id)| id)
            .unwrap()
            .to_string()
    }

    fn channel_title(&self) -> String {
        self.name.clone()
    }
}

pub struct ImportItem {
    pub sub_state: RefreshState,
    pub channel_title: String,
    pub channel_id: String,
}

impl ImportItem {
    /// Checks whether the import of the channel is waiting or running.
    pub const fn is_being_imported(&self) -> bool {
        matches!(
            self.sub_state,
            RefreshState::ToBeRefreshed | RefreshState::Refreshing
        )
    }
}

impl<T: Import> From<T> for ImportItem {
    fn from(item: T) -> Self {
        Self {
            sub_state: RefreshState::Completed,
            channel_title: item.channel_title(),
            channel_id: item.channel_id(),
        }
    }
}

impl ListItem for ImportItem {
    fn id(&self) -> &str {
        &self.channel_id
    }
}

impl Display for ImportItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.sub_state, self.channel_title)
    }
}

#[cfg(test)]
mod tests {
    use super::{NewPipe, YoutubeCsv};

    #[test]
    fn non_english_headers() {
        let csv = concat!(
            "Kanal Kimliği,Kanal URL'si,Kanal Başlığı\n",
            "UC-ocBsC30pAnk5pxJXvnXLg,http://www.youtube.com/channel/UC-ocBsC30pAnk5pxJXvnXLg,Humphrey Wittingtonsworth IV\n",
            "UCotlzoNU0DtqlbpBw5m-6Fg,http://www.youtube.com/channel/UCotlzoNU0DtqlbpBw5m-6Fg,JustRecycle.",
        );

        let items = YoutubeCsv::read_subscriptions(csv.as_bytes()).unwrap();
        let item = &items[0];

        assert_eq!(items.len(), 2);
        assert_eq!(item.channel_id, "UC-ocBsC30pAnk5pxJXvnXLg");
        assert_eq!(item.channel_title, "Humphrey Wittingtonsworth IV");
    }

    #[test]
    fn newpipe() {
        let json = serde_json::json!({
            "app_version": "0.28.5",
            "app_version_int": 1010,
            "subscriptions": [
                {
                    "service_id": 0,
                    "url": "http://www.youtube.com/channel/UC-ocBsC30pAnk5pxJXvnXLg",
                    "name": "JustRecycle."
                }
            ]
        });

        let s: NewPipe = serde_json::from_value(json).unwrap();

        assert_eq!(s.subscriptions.len(), 1);
    }

    #[test]
    fn pipepipe() {
        let json = serde_json::json!({
            "subscriptions": [
                {
                    "service_id": 0,
                    "url": "http://www.youtube.com/channel/UC-ocBsC30pAnk5pxJXvnXLg",
                    "name": "JustRecycle."
                }
            ]
        });

        let s: NewPipe = serde_json::from_value(json).unwrap();

        assert_eq!(s.subscriptions.len(), 1);
    }
}
