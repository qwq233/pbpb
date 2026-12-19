use std::{collections::HashMap, path::Path};

use axum::{
    body::{Body, Bytes, to_bytes},
    http::{HeaderMap, header::CONTENT_TYPE},
};
use futures_util::{Stream, StreamExt, TryStreamExt};
use serde_json::Value;
use sha1::{Digest, Sha1};
use tempfile::TempPath;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::{fs::File, io::AsyncWriteExt};

use crate::api::{Error, Result};

const INLINE: usize = 8 * 1024 * 1024;
pub const LIFETIME: i64 = 30 * 86400;
pub const URL_LIMIT: usize = 8192;
const OVERHEAD: usize = 64 * 1024;

#[derive(Default)]
pub struct Content {
    pub bytes: Vec<u8>,
    pub file: Option<TempPath>,
    pub digest: [u8; 20],
    pub size: usize,
}

impl Content {
    pub async fn read(self) -> Result<Vec<u8>> {
        match self.file {
            Some(path) => Ok(tokio::fs::read(path).await?),
            None => Ok(self.bytes),
        }
    }

    async fn stream(
        mut chunks: impl Stream<Item = Result<Bytes>> + Unpin,
        tmp: &Path,
        limit: usize,
    ) -> Result<Self> {
        let mut data = Self::default();
        let mut hash = Sha1::new();
        let mut output = None;
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk?;
            data.size += chunk.len();
            if data.size > limit {
                return Err(Error::large());
            }
            hash.update(&chunk);
            if data.size > INLINE && output.is_none() {
                let (file, path) = tempfile::Builder::new()
                    .prefix("pbpb-")
                    .tempfile_in(tmp)?
                    .into_parts();
                let mut file = File::from_std(file);
                file.write_all(&data.bytes).await?;
                data.bytes = Vec::new();
                data.file = Some(path);
                output = Some(file);
            }
            if let Some(file) = &mut output {
                file.write_all(&chunk).await?;
            } else {
                data.bytes.extend_from_slice(&chunk);
            }
        }
        if let Some(mut file) = output {
            file.flush().await?;
            file.sync_all().await?;
        }
        data.digest = hash.finalize().into();
        Ok(data)
    }

    async fn from_bytes(bytes: Vec<u8>, tmp: &Path, limit: usize) -> Result<Self> {
        Self::stream(futures_util::stream::iter([Ok(bytes.into())]), tmp, limit).await
    }
}

pub struct Upload {
    pub content: Content,
    pub filename: String,
    pub private: bool,
    pub sunset: Option<String>,
}

impl Upload {
    pub fn expires(&self, now: i64) -> Result<i64> {
        let Some(s) = &self.sunset else {
            return Ok(now + LIFETIME * 1000);
        };
        let bad = || Error::bad("invalid sunset");
        let date = if let Ok(seconds) = s.trim().parse::<i64>() {
            if !(1..=LIFETIME).contains(&seconds) {
                return Err(bad());
            }
            now + seconds * 1000
        } else {
            let dt = OffsetDateTime::parse(s, &Rfc3339).map_err(|_| bad())?;
            (dt.unix_timestamp_nanos() / 1_000_000) as i64
        };
        if date <= now || date > now + LIFETIME * 1000 {
            return Err(bad());
        }
        Ok(date)
    }

    pub fn normalize_url(&mut self) -> Result<()> {
        let bytes = &mut self.content.bytes;
        let invalid = || Error::bad("invalid url");
        if self.content.size > URL_LIMIT {
            return Err(invalid());
        }
        let raw = std::str::from_utf8(bytes)
            .map_err(|_| invalid())?
            .split_whitespace()
            .next()
            .ok_or_else(invalid)?;
        let location = match url::Url::parse(raw) {
            Ok(url) if matches!(url.scheme(), "https" | "http") => {
                if raw.is_ascii() {
                    raw.to_owned()
                } else {
                    url.to_string()
                }
            }
            // The upstream short-URL client also accepts numeric relative locations.
            Err(_) if raw.bytes().all(|b| b.is_ascii_digit() || b == b'.') => raw.to_owned(),
            _ => return Err(invalid()),
        };
        if location.len() > URL_LIMIT || location.chars().any(char::is_control) {
            return Err(invalid());
        }
        *bytes = location.into_bytes();
        self.content.digest = Sha1::digest(&*bytes).into();
        self.content.size = bytes.len();
        self.filename.clear();
        Ok(())
    }

    pub async fn parse(headers: &HeaderMap, body: Body, tmp: &Path, limit: usize) -> Result<Self> {
        let ct = headers
            .get(CONTENT_TYPE)
            .and_then(|s| s.to_str().ok())
            .unwrap_or("");
        let media = ct.split(';').next().unwrap().trim().to_ascii_lowercase();
        let mut fields: HashMap<String, String> = HashMap::new();
        let mut filename = String::new();
        let mut content = None;
        let missing = || Error::bad("no post content");
        let invalid = || Error::bad("invalid request params");
        match media.as_str() {
            "multipart/form-data" | "multipart/mixed" => {
                let normalized = format!(
                    "multipart/form-data;{}",
                    ct.split_once(';').ok_or_else(invalid)?.1
                );
                let boundary = multer::parse_boundary(normalized).map_err(|_| invalid())?;
                let metadata = ["filename", "private", "p", "sunset", "s"];
                let mut limits = multer::SizeLimit::new().whole_stream((limit + OVERHEAD) as u64);
                for name in metadata {
                    limits = limits.for_field(name, 4096);
                }
                let mut multipart = multer::Multipart::with_constraints(
                    body.into_data_stream(),
                    boundary,
                    multer::Constraints::new().size_limit(limits),
                );
                let multipart_error = |e| match e {
                    multer::Error::StreamSizeExceeded { .. } => Error::large(),
                    _ => invalid(),
                };
                // A text field named "f" is the filename if another part supplies the content.
                let mut fallback = None;
                while let Some(field) = multipart.next_field().await.map_err(multipart_error)? {
                    let name = field.name().unwrap_or("").to_owned();
                    if name == "f" && field.file_name().is_none() {
                        fallback = Some(
                            Content::stream(field.map_err(multipart_error), tmp, limit).await?,
                        );
                    } else if matches!(name.as_str(), "content" | "c" | "file" | "f")
                        && content.is_none()
                    {
                        filename = field.file_name().unwrap_or("").to_owned();
                        content = Some(
                            Content::stream(field.map_err(multipart_error), tmp, limit).await?,
                        );
                    } else if metadata.contains(&name.as_str()) {
                        let value = field.bytes().await.map_err(multipart_error)?;
                        fields.insert(
                            name,
                            String::from_utf8(value.to_vec()).map_err(|_| invalid())?,
                        );
                    }
                }
                if let Some(f) = fallback {
                    if content.is_none() {
                        content = Some(f);
                    } else if f.size <= 4096 {
                        fields.insert(
                            "f".into(),
                            String::from_utf8(f.bytes).map_err(|_| invalid())?,
                        );
                    } else {
                        return Err(invalid());
                    }
                }
            }
            "text/plain" | "application/octet-stream" => {
                let chunks = body
                    .into_data_stream()
                    .map_err(|_| Error::bad("invalid request body"));
                content = Some(Content::stream(chunks, tmp, limit).await?);
            }
            "application/json" | "application/x-www-form-urlencoded" | "" => {
                let buf = to_bytes(body, limit * 6 + OVERHEAD)
                    .await
                    .map_err(|_| Error::large())?;
                if buf.is_empty() {
                    return Err(missing());
                }
                fields = if media == "application/json" {
                    let map: HashMap<String, Value> =
                        serde_json::from_slice(&buf).map_err(|_| invalid())?;
                    map.into_iter()
                        .map(|(k, v)| match v {
                            Value::String(s) => Ok((k, s)),
                            Value::Number(n) => Ok((k, n.to_string())),
                            Value::Bool(b) => Ok((k, u8::from(b).to_string())),
                            _ => Err(invalid()),
                        })
                        .collect::<Result<_>>()?
                } else {
                    serde_urlencoded::from_bytes(&buf).map_err(|_| invalid())?
                };
                let value = ["content", "c", "file", "f"]
                    .into_iter()
                    .find_map(|k| fields.remove(k))
                    .ok_or_else(missing)?;
                content = Some(Content::from_bytes(value.into_bytes(), tmp, limit).await?);
            }
            _ => return Err(Error::bad("unsupported content type")),
        }
        let content = content.ok_or_else(missing)?;
        if content.size == 0 && filename.is_empty() {
            return Err(missing());
        }
        if let Some(name) = fields.remove("filename").or_else(|| fields.remove("f")) {
            filename = name;
        }
        if filename.len() > 4096 {
            return Err(invalid());
        }
        let private = match fields
            .remove("private")
            .or_else(|| fields.remove("p"))
            .as_deref()
        {
            Some("1") => true,
            None | Some("0" | "") => false,
            _ => return Err(invalid()),
        };
        Ok(Self {
            content,
            filename,
            private,
            sunset: fields.remove("sunset").or_else(|| fields.remove("s")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_boundaries() {
        let mut upload = Upload {
            content: Content::default(),
            filename: String::new(),
            private: false,
            sunset: None,
        };
        assert_eq!(upload.expires(0).unwrap(), 2_592_000_000);
        upload.sunset = Some("1970-01-31T00:00:00Z".into());
        assert_eq!(upload.expires(0).unwrap(), 2_592_000_000);
        for invalid in ["1970-01-31T00:00:00.001Z", "0", "-1", "2592001", "garbage"] {
            upload.sunset = Some(invalid.into());
            assert!(upload.expires(0).is_err());
        }
    }

    #[tokio::test]
    async fn content_limits_and_temp_lifetime() {
        let dir = tempfile::tempdir_in("target").unwrap();
        let max = 32 * 1024 * 1024;
        let inline = Content::from_bytes(vec![1; INLINE], dir.path(), max)
            .await
            .unwrap();
        assert!(inline.file.is_none());
        let large = Content::from_bytes(vec![2; max], dir.path(), max)
            .await
            .unwrap();
        assert!(large.file.as_ref().unwrap().is_file());
        assert!(large.bytes.is_empty());
        drop(large);
        let err = Content::from_bytes(vec![3; max + 1], dir.path(), max).await;
        assert!(matches!(
            err,
            Err(Error(axum::http::StatusCode::PAYLOAD_TOO_LARGE, _))
        ));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}
