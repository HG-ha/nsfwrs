//! Optional Redis layer for multi-replica cluster deployments:
//! - Shared L0 result cache with O(1) generation-counter invalidation (`nsfwrs:list_gen`)
//! - Shared recent-hash repeat counter (`nsfwrs:rep:<project_id>:<sha256>`)
//! - Pub/Sub instant config reload notification (`nsfwrs:config:reload`)

#[cfg(feature = "redis-cache")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "redis-cache")]
use std::sync::Arc;

#[cfg(feature = "redis-cache")]
use redis::aio::ConnectionManager;
#[cfg(feature = "redis-cache")]
use redis::AsyncCommands;
#[cfg(feature = "redis-cache")]
use tokio::sync::Notify;

#[cfg(feature = "redis-cache")]
pub const CONFIG_RELOAD_CHANNEL: &str = "nsfwrs:config:reload";
#[cfg(feature = "redis-cache")]
const LIST_GEN_KEY: &str = "nsfwrs:list_gen";

#[derive(Clone)]
pub struct RedisCache {
    #[cfg(feature = "redis-cache")]
    url: String,
    #[cfg(feature = "redis-cache")]
    conn: ConnectionManager,
    #[cfg(feature = "redis-cache")]
    connected: Arc<AtomicBool>,
    #[cfg(not(feature = "redis-cache"))]
    _disabled: (),
}

impl RedisCache {
    #[cfg(feature = "redis-cache")]
    pub async fn connect(url: &str) -> Result<Self, String> {
        let client = redis::Client::open(url).map_err(|e| format!("Invalid Redis URL: {}", e))?;
        let cfg = redis::aio::ConnectionManagerConfig::new()
            .set_connection_timeout(std::time::Duration::from_secs(5))
            .set_response_timeout(std::time::Duration::from_secs(5));
        let conn = ConnectionManager::new_with_config(client, cfg)
            .await
            .map_err(|e| format!("Failed to connect Redis {}: {}", redact_url(url), e))?;
        let mut ping_conn = conn.clone();
        let _: String = redis::cmd("PING")
            .query_async(&mut ping_conn)
            .await
            .map_err(|e| format!("Redis PING failed: {}", e))?;
        Ok(Self {
            url: url.to_string(),
            conn,
            connected: Arc::new(AtomicBool::new(true)),
        })
    }

    #[cfg(not(feature = "redis-cache"))]
    pub async fn connect(_url: &str) -> Result<Self, String> {
        Err("NSFWRS_REDIS_URL is set, but nsfwrs was compiled without the 'redis-cache' feature".into())
    }

    pub fn is_connected(&self) -> bool {
        #[cfg(feature = "redis-cache")]
        {
            self.connected.load(Ordering::Relaxed)
        }
        #[cfg(not(feature = "redis-cache"))]
        {
            false
        }
    }

    pub async fn ping(&self) -> bool {
        #[cfg(feature = "redis-cache")]
        {
            let mut c = self.conn.clone();
            let ok = redis::cmd("PING").query_async::<String>(&mut c).await.is_ok();
            self.connected.store(ok, Ordering::Relaxed);
            ok
        }
        #[cfg(not(feature = "redis-cache"))]
        {
            false
        }
    }

    #[cfg(feature = "redis-cache")]
    async fn current_gen(&self) -> u64 {
        let mut c = self.conn.clone();
        match c.get::<_, Option<u64>>(LIST_GEN_KEY).await {
            Ok(Some(g)) => {
                self.connected.store(true, Ordering::Relaxed);
                g
            }
            Ok(None) => {
                self.connected.store(true, Ordering::Relaxed);
                0
            }
            Err(_) => {
                self.connected.store(false, Ordering::Relaxed);
                0
            }
        }
    }

    pub async fn get_cached(&self, key: &str) -> Option<String> {
        #[cfg(feature = "redis-cache")]
        {
            let gen = self.current_gen().await;
            let full = format!("nsfwrs:c:{}:{}", gen, key);
            let mut c = self.conn.clone();
            match c.get::<_, Option<String>>(&full).await {
                Ok(v) => {
                    self.connected.store(true, Ordering::Relaxed);
                    v
                }
                Err(_) => {
                    self.connected.store(false, Ordering::Relaxed);
                    None
                }
            }
        }
        #[cfg(not(feature = "redis-cache"))]
        {
            let _ = key;
            None
        }
    }

    pub async fn current_list_gen(&self) -> u64 {
        #[cfg(feature = "redis-cache")]
        {
            self.current_gen().await
        }
        #[cfg(not(feature = "redis-cache"))]
        {
            0
        }
    }

    pub async fn set_cached_with_gen(&self, key: &str, value_json: &str, ttl_secs: u64, captured_gen: Option<u64>) {
        #[cfg(feature = "redis-cache")]
        {
            if ttl_secs == 0 {
                return;
            }
            let gen = match captured_gen {
                Some(g) => g,
                None => self.current_gen().await,
            };
            let full = format!("nsfwrs:c:{}:{}", gen, key);
            let mut c = self.conn.clone();
            let res: Result<(), _> = c.set_ex(&full, value_json, ttl_secs).await;
            self.connected.store(res.is_ok(), Ordering::Relaxed);
        }
        #[cfg(not(feature = "redis-cache"))]
        {
            let _ = (key, value_json, ttl_secs, captured_gen);
        }
    }

    /// O(1) cluster-wide L0 cache invalidation whenever hash lists change.
    pub async fn bump_list_gen(&self) {
        #[cfg(feature = "redis-cache")]
        {
            let mut c = self.conn.clone();
            let res: Result<u64, _> = c.incr(LIST_GEN_KEY, 1).await;
            self.connected.store(res.is_ok(), Ordering::Relaxed);
        }
    }

    /// Shared sliding repeat counter for text spam detection across cluster nodes.
    /// Uses an atomic Lua script so `INCR` and `EXPIRE` can never leave a permanent key without TTL.
    pub async fn incr_recent_hash(&self, project_id: i64, sha256: &str, window_secs: i64) -> Option<u64> {
        #[cfg(feature = "redis-cache")]
        {
            let key = format!("nsfwrs:rep:{}:{}", project_id, sha256);
            let mut c = self.conn.clone();
            const LUA_INCR_EXPIRE: &str = r#"
                local n = redis.call('INCR', KEYS[1])
                local ttl = tonumber(ARGV[1])
                if ttl and ttl > 0 and (n == 1 or redis.call('TTL', KEYS[1]) < 0) then
                    redis.call('EXPIRE', KEYS[1], ttl)
                end
                return n
            "#;
            let count: u64 = match redis::cmd("EVAL")
                .arg(LUA_INCR_EXPIRE)
                .arg(1)
                .arg(&key)
                .arg(window_secs)
                .query_async(&mut c)
                .await
            {
                Ok(n) => n,
                Err(_) => {
                    self.connected.store(false, Ordering::Relaxed);
                    return None;
                }
            };
            self.connected.store(true, Ordering::Relaxed);
            Some(count)
        }
        #[cfg(not(feature = "redis-cache"))]
        {
            let _ = (project_id, sha256, window_secs);
            None
        }
    }

    pub async fn publish_config_reload(&self, version: u64) {
        #[cfg(feature = "redis-cache")]
        {
            let mut c = self.conn.clone();
            let res: Result<usize, _> = c.publish(CONFIG_RELOAD_CHANNEL, version.to_string()).await;
            self.connected.store(res.is_ok(), Ordering::Relaxed);
        }
        #[cfg(not(feature = "redis-cache"))]
        {
            let _ = version;
        }
    }

    #[cfg(feature = "redis-cache")]
    pub fn spawn_config_subscriber(&self, notify: Arc<Notify>) {
        let url = self.url.clone();
        let connected = Arc::clone(&self.connected);
        tokio::spawn(async move {
            use futures_util::StreamExt;
            loop {
                match redis::Client::open(url.as_str()) {
                    Ok(client) => match client.get_async_pubsub().await {
                        Ok(mut pubsub) => {
                            if pubsub.subscribe(CONFIG_RELOAD_CHANNEL).await.is_ok() {
                                connected.store(true, Ordering::Relaxed);
                                let mut stream = pubsub.on_message();
                                while let Some(_msg) = stream.next().await {
                                    notify.notify_one();
                                }
                            }
                        }
                        Err(_) => {
                            connected.store(false, Ordering::Relaxed);
                        }
                    },
                    Err(_) => {
                        connected.store(false, Ordering::Relaxed);
                    }
                }
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
        });
    }

    #[cfg(not(feature = "redis-cache"))]
    pub fn spawn_config_subscriber(&self, _notify: std::sync::Arc<tokio::sync::Notify>) {}
}

#[cfg(feature = "redis-cache")]
fn redact_url(url: &str) -> String {
    if let Some(at) = url.rfind('@') {
        if let Some(scheme_end) = url.find("://") {
            return format!("{}://***@{}", &url[..scheme_end], &url[at + 1..]);
        }
    }
    url.to_string()
}
