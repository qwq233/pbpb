use std::{
    collections::HashSet,
    fmt::Write,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

use axum::body::Body;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectOptions, Database, DatabaseConnection,
    DatabaseTransaction, EntityTrait, IntoActiveModel, PaginatorTrait, QueryFilter, QuerySelect,
    Set, TransactionTrait,
    sqlx::sqlite::{SqliteJournalMode, SqliteSynchronous},
};
use sea_orm_migration::MigratorTrait;
use time::OffsetDateTime;
use tokio::{fs, sync::RwLock};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use crate::{
    api::{Error, Result},
    input::Upload,
    schema::{
        Migrator, garbage, namespace,
        paste::{Column as Col, Entity as Paste, Model},
    },
};

pub struct Store {
    db: DatabaseConnection,
    pub tmp: PathBuf,
    blobs: PathBuf,
    gate: RwLock<()>,
    _lock: std::fs::File,
}

pub struct Target {
    pub namespace: String,
    pub label: Option<String>,
    pub key: Option<String>,
    pub redirect: bool,
}

impl Target {
    fn filter(&self) -> sea_orm::sea_query::Expr {
        if self.namespace.is_empty() {
            Col::Id.eq(self.key.as_deref().unwrap_or_default())
        } else {
            Col::Label.eq(self.label.as_deref().unwrap_or_default())
        }
    }
}

pub fn now() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn ids(digest: &[u8; 20]) -> (String, String, String) {
    let mut bytes = [0_u8; 21];
    bytes[1..].copy_from_slice(digest);
    let mut hex = String::with_capacity(40);
    for b in digest {
        write!(hex, "{b:02x}").unwrap();
    }
    (
        hex,
        URL_SAFE_NO_PAD.encode(bytes),
        URL_SAFE_NO_PAD.encode(&bytes[18..]),
    )
}

fn active(namespace: &str, at: i64) -> sea_orm::Select<Paste> {
    Paste::find()
        .filter(Col::Namespace.eq(namespace))
        .filter(Col::Expires.gt(at))
}

async fn remove_pastes(tx: &DatabaseTransaction, filter: Condition) -> Result<()> {
    let blobs = Paste::find()
        .select_only()
        .column(Col::Blob)
        .filter(filter.clone())
        .filter(Col::Blob.is_not_null())
        .into_tuple::<String>()
        .all(tx)
        .await?;
    if !blobs.is_empty() {
        garbage::Entity::insert_many(
            blobs
                .into_iter()
                .map(|name| garbage::ActiveModel { name: Set(name) }),
        )
        .exec(tx)
        .await?;
    }
    Paste::delete_many().filter(filter).exec(tx).await?;
    Ok(())
}

impl Store {
    pub async fn open(dir: &Path) -> anyhow::Result<Self> {
        let tmp = dir.join("tmp");
        let blobs = dir.join("blobs");
        fs::create_dir_all(&tmp).await?;
        fs::create_dir_all(&blobs).await?;
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("pbpb.lock"))?;
        lock.try_lock()
            .map_err(|e| anyhow::anyhow!("cannot lock data directory: {e}"))?;
        let path = dir.join("pbpb.sqlite3");
        let mut options = ConnectOptions::new("sqlite://?mode=rwc");
        options
            .map_sqlx_sqlite_opts(move |opts| {
                opts.filename(&path)
                    .journal_mode(SqliteJournalMode::Wal)
                    .synchronous(SqliteSynchronous::Full)
                    .foreign_keys(true)
                    .busy_timeout(Duration::from_secs(5))
            })
            .max_connections(1)
            .min_connections(1)
            .sqlx_logging(false);
        let db = Database::connect(options).await?;
        Migrator::up(&db, None).await?;
        let store = Self {
            db,
            tmp,
            blobs,
            gate: RwLock::new(()),
            _lock: lock,
        };
        store.recover().await?;
        store.cleanup().await?;
        Ok(store)
    }

    async fn recover(&self) -> anyhow::Result<()> {
        let live: HashSet<String> = Paste::find()
            .select_only()
            .column(Col::Blob)
            .filter(Col::Blob.is_not_null())
            .into_tuple::<String>()
            .all(&self.db)
            .await?
            .into_iter()
            .collect();
        for dir in [&self.tmp, &self.blobs] {
            let mut files = fs::read_dir(dir).await?;
            while let Some(entry) = files.next_entry().await? {
                let name = entry.file_name().to_string_lossy().into_owned();
                let managed = if dir == &self.tmp {
                    name.starts_with("pbpb-")
                } else {
                    Uuid::parse_str(&name).is_ok() && !live.contains(&name)
                };
                if managed && entry.file_type().await?.is_file() {
                    fs::remove_file(entry.path()).await?;
                }
            }
        }
        Ok(())
    }

    async fn purge(&self) -> Result<()> {
        let garbage = garbage::Entity::find().all(&self.db).await?;
        for item in garbage {
            if Uuid::parse_str(&item.name).is_err() {
                continue;
            }
            if let Err(err) = fs::remove_file(self.blobs.join(&item.name)).await
                && err.kind() != ErrorKind::NotFound
            {
                tracing::warn!(%err, "blob deletion will be retried");
                continue;
            }
            garbage::Entity::delete_by_id(item.name)
                .exec(&self.db)
                .await?;
        }
        Ok(())
    }

    pub async fn cleanup(&self) -> Result<()> {
        let at = now();
        loop {
            let _guard = self.gate.write().await;
            let ids = Paste::find()
                .select_only()
                .column(Col::Id)
                .filter(Col::Expires.lte(at))
                .limit(256)
                .into_tuple::<String>()
                .all(&self.db)
                .await?;
            if !ids.is_empty() {
                let txn = self.db.begin().await?;
                remove_pastes(
                    &txn,
                    Condition::all().add(Col::Id.is_in(ids.iter().cloned())),
                )
                .await?;
                txn.commit().await?;
            }
            self.purge().await?;
            if ids.len() < 256 {
                break;
            }
        }
        Ok(())
    }

    pub async fn worker(&self) {
        let mut timer = tokio::time::interval(Duration::from_secs(60));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        timer.tick().await;
        loop {
            timer.tick().await;
            if let Err(error) = self.cleanup().await {
                tracing::error!(?error, "cleanup failed, retrying next minute");
            }
        }
    }

    pub async fn count(&self, ns: &str) -> Result<u64> {
        Ok(active(ns, now()).count(&self.db).await?)
    }

    pub async fn namespace(&self, name: &str) -> Result<String> {
        Ok(namespace::Entity::find_by_id(name.to_owned())
            .one(&self.db)
            .await?
            .ok_or_else(Error::missing)?
            .secret)
    }

    pub async fn register(&self, name: &str) -> Result<String> {
        let _guard = self.gate.write().await;
        if namespace::Entity::find_by_id(name.to_owned())
            .one(&self.db)
            .await?
            .is_some()
        {
            return Err(Error::conflict("duplicate"));
        }
        let secret = Uuid::new_v4().to_string();
        namespace::ActiveModel {
            name: Set(name.to_owned()),
            secret: Set(secret.clone()),
        }
        .insert(&self.db)
        .await?;
        Ok(secret)
    }

    pub async fn get(&self, ns: &str, id: &str, metadata: bool) -> Result<(Model, Body)> {
        let _guard = self.gate.read().await;
        let filter = if !ns.is_empty() || id.starts_with('~') {
            Col::Label.eq(id)
        } else {
            match id.len() {
                4 => Col::Short.eq(id),
                28 => Col::Long.eq(id),
                40 => Col::Digest.eq(id),
                _ => return Err(Error::missing()),
            }
        };
        let mut row = active(ns, now())
            .filter(filter)
            .one(&self.db)
            .await?
            .ok_or_else(Error::missing)?;
        let body = if metadata && !row.redirect {
            Body::empty()
        } else if let Some(name) = &row.blob {
            let file = fs::File::open(self.blobs.join(name)).await?;
            Body::from_stream(ReaderStream::new(file))
        } else {
            Body::from(row.content.take().unwrap_or_default())
        };
        Ok((row, body))
    }

    pub async fn delete(&self, target: Target) -> Result<Model> {
        let _guard = self.gate.write().await;
        let row = active(&target.namespace, now())
            .filter(target.filter())
            .one(&self.db)
            .await?
            .ok_or_else(Error::missing)?;
        let txn = self.db.begin().await?;
        remove_pastes(&txn, Condition::all().add(Col::Id.eq(&row.id))).await?;
        txn.commit().await?;
        if let Err(error) = self.purge().await {
            tracing::warn!(?error, "deferred file deletion");
        }
        Ok(row)
    }

    pub async fn save(
        &self,
        target: Target,
        mut upload: Upload,
        headers: String,
    ) -> Result<(Model, &'static str)> {
        let _guard = self.gate.write().await;
        let at = now();
        let expires = upload.expires(at)?;
        let ns = &target.namespace;
        let old = if target.key.is_some() {
            Some(
                active(ns, at)
                    .filter(target.filter())
                    .one(&self.db)
                    .await?
                    .ok_or_else(Error::missing)?,
            )
        } else {
            None
        };
        let redirect = old.as_ref().map_or(target.redirect, |r| r.redirect);
        if redirect {
            upload.normalize_url()?;
        }
        let private = old.as_ref().map_or(upload.private, |r| r.private);
        let data = &mut upload.content;
        let (digest, long, short) = ids(&data.digest);
        if let Some(mut found) = active(ns, at)
            .filter(Col::Digest.eq(&digest))
            .one(&self.db)
            .await?
        {
            if private != found.private
                || redirect != found.redirect
                || old.as_ref().is_some_and(|row| row.id != found.id)
                || (target.label.is_some() && target.label != found.label)
            {
                return Err(Error::conflict("content already exists"));
            }
            // The filename only selects the representation in this receipt.
            found.filename = upload.filename;
            return Ok((found, "already exists"));
        }
        if old.is_none()
            && let Some(label) = &target.label
            && active(ns, at)
                .filter(Col::Label.eq(label))
                .one(&self.db)
                .await?
                .is_some()
        {
            return Err(Error::conflict("label already exists."));
        }

        let id = old
            .as_ref()
            .map_or_else(|| Uuid::new_v4().to_string(), |r| r.id.clone());
        let short = if private
            || !ns.is_empty()
            || active(ns, at)
                .filter(Col::Short.eq(&short))
                .filter(Col::Id.ne(&id))
                .one(&self.db)
                .await?
                .is_some()
        {
            None
        } else {
            Some(short)
        };

        let blob = if let Some(path) = data.file.take() {
            let name = Uuid::new_v4().to_string();
            // The cleanup worker owns the file until its row commits.
            garbage::ActiveModel {
                name: Set(name.clone()),
            }
            .insert(&self.db)
            .await?;
            path.persist_noclobber(self.blobs.join(&name))
                .map_err(|e| e.error)?;
            #[cfg(unix)]
            fs::File::open(&self.blobs).await?.sync_all().await?;
            Some(name)
        } else {
            None
        };
        let txn = self.db.begin().await?;
        if let Some(name) = &blob {
            garbage::Entity::delete_by_id(name.clone())
                .exec(&txn)
                .await?;
        }
        let label = old.as_ref().and_then(|r| r.label.clone()).or(target.label);
        let mut conflicts = Condition::any().add(Col::Digest.eq(&digest));
        if let Some(s) = &short {
            conflicts = conflicts.add(Col::Short.eq(s));
        }
        if let Some(l) = &label {
            conflicts = conflicts.add(Col::Label.eq(l));
        }
        remove_pastes(
            &txn,
            Condition::all()
                .add(Col::Namespace.eq(ns))
                .add(Col::Expires.lte(at))
                .add(conflicts),
        )
        .await?;
        if let Some(name) = old.as_ref().and_then(|r| r.blob.clone()) {
            garbage::ActiveModel { name: Set(name) }
                .insert(&txn)
                .await?;
        }
        let row = Model {
            id,
            long,
            short,
            private,
            namespace: ns.clone(),
            digest,
            size: data.size as i64,
            created: old.as_ref().map_or(at, |r| r.created),
            expires: old.as_ref().map_or(expires, |r| r.expires),
            label,
            redirect,
            filename: upload.filename,
            headers,
            content: blob.is_none().then(|| std::mem::take(&mut data.bytes)),
            blob,
        };
        let model = row.into_active_model().reset_all();
        let (saved, status) = if old.is_some() {
            (model.update(&txn).await?, "updated")
        } else {
            (model.insert(&txn).await?, "created")
        };
        txn.commit().await?;
        if let Err(error) = self.purge().await {
            tracing::warn!(?error, "deferred file deletion");
        }
        Ok((saved, status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_ids() {
        use sha1::{Digest, Sha1};
        let (digest, long, short) = ids(&Sha1::digest(b"test\n").into());
        assert_eq!(digest, "4e1243bd22c66e76c2ba9eddc1f91394e57f9f83");
        assert_eq!(long, "AE4SQ70ixm52wrqe3cH5E5Tlf5-D");
        assert_eq!(short, "f5-D");
    }

    #[tokio::test]
    async fn cleanup_without_a_read_removes_only_expired_files() {
        let dir = tempfile::tempdir_in("target").unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        let at = now();
        let mut paths = Vec::new();
        for (id, expires) in [("past", at), ("live", at + 60_000)] {
            let name = Uuid::new_v4().to_string();
            let path = store.blobs.join(&name);
            fs::write(&path, b"file").await.unwrap();
            paths.push(path);
            Model {
                id: id.into(),
                namespace: String::new(),
                digest: id.into(),
                long: id.into(),
                short: None,
                label: None,
                private: false,
                redirect: false,
                created: at - 1000,
                expires,
                size: 4,
                filename: String::new(),
                headers: "{}".into(),
                content: None,
                blob: Some(name),
            }
            .into_active_model()
            .reset_all()
            .insert(&store.db)
            .await
            .unwrap();
        }
        store.cleanup().await.unwrap();
        assert!(!paths[0].exists() && paths[1].is_file());
        let live = Paste::find_by_id("live")
            .one(&store.db)
            .await
            .unwrap()
            .unwrap();
        let mut invalid = live.clone().into_active_model();
        invalid.expires = Set(live.created + crate::input::LIFETIME * 1000 + 1);
        assert!(invalid.update(&store.db).await.is_err());
        let mut both = live.into_active_model();
        both.content = Set(Some(b"file".to_vec()));
        assert!(both.update(&store.db).await.is_err());
        assert_eq!(Paste::find().count(&store.db).await.unwrap(), 1);
        assert_eq!(garbage::Entity::find().count(&store.db).await.unwrap(), 0);
        store.db.close_by_ref().await.unwrap();
        drop(store);
        dir.close().unwrap();
    }
}
