use super::*;

/// `FILE_CLASS_TTL_DAYS`, for example `run=30,temp=1`.
pub(super) fn parse_class_ttls(raw: Option<&str>) -> Result<BTreeMap<String, i64>> {
    let bad = || ServerError::Encoding("FILE_CLASS_TTL_DAYS must be class=days,...".to_owned());
    raw.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|pair| {
            let (class, days) = pair.split_once('=').ok_or_else(bad)?;
            let days: i64 = days.trim().parse().map_err(|_| bad())?;
            let ttl = days.checked_mul(86_400_000).filter(|&n| n > 0);
            Ok((class.trim().to_owned(), ttl.ok_or_else(bad)?))
        })
        .collect()
}

/// Configuration for [`SyncService`].
#[derive(Clone, Debug)]
pub struct ServiceConfig {
    pub jwt_secret: String,
    pub jwt_secret_previous: Option<String>,
    pub allowed_apps: BTreeSet<String>,
    pub web_origins: BTreeSet<String>,
    pub max_push_ops: usize,
    pub storage_cap_bytes: u64,
    pub file_cap_bytes: u64,
    pub file_cap_count: u64,
    /// Lifetime of files uploaded with `?class=name`; other files never expire.
    pub file_class_ttl_ms: BTreeMap<String, i64>,
    pub blob_spill_bytes: usize,
    pub single_owner: bool,
    pub owner_account_id: Option<String>,
    pub rate_limit_per_minute: u64,
    pub recovery_app: Option<String>,
    pub enrolment_claim_secret: Option<String>,
    /// Optional 32-byte Ed25519 root public signing key (`OWNER_ROOT_SIGN_KEY`, 64 lowercase hex chars).
    /// Enables zero-secret single-owner claiming where `POST /v2/owner/claim` verifies that the signed
    /// root roster entry's `sign_key` matches this public key instead of requiring a shared claim secret.
    pub owner_root_sign_key: Option<[u8; 32]>,
    /// The account service's Ed25519 key; access and recovery tickets are checked against it.
    pub ticket_public_key: Option<[u8; 32]>,
    /// Whose ticket and proof texts are accepted (`APP_PROFILE`); Ward where not set.
    pub app: &'static rightkit_account_client::AppProfile,
}

impl ServiceConfig {
    pub fn new(jwt_secret: impl Into<String>, allowed_apps: BTreeSet<String>) -> Self {
        Self {
            jwt_secret: jwt_secret.into(),
            jwt_secret_previous: None,
            allowed_apps,
            web_origins: BTreeSet::new(),
            max_push_ops: DEFAULT_MAX_PUSH_OPS,
            storage_cap_bytes: DEFAULT_STORAGE_CAP_BYTES,
            file_cap_bytes: DEFAULT_FILE_STORAGE_CAP_BYTES,
            file_cap_count: DEFAULT_FILE_CAP_COUNT,
            file_class_ttl_ms: BTreeMap::new(),
            blob_spill_bytes: DEFAULT_BLOB_SPILL_BYTES,
            single_owner: false,
            owner_account_id: None,
            rate_limit_per_minute: DEFAULT_RATE_LIMIT_PER_MINUTE,
            recovery_app: None,
            enrolment_claim_secret: None,
            owner_root_sign_key: None,
            ticket_public_key: None,
            app: &rightkit_account_client::WARD,
        }
    }

    /// Build configuration from a key-value lookup (environment secrets and vars).
    /// Fails closed on any unrecognized `DEPLOYMENT_MODE`.
    pub fn from_env_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        // An unknown app must not fall back to another app's texts.
        let app = match get("APP_PROFILE").as_deref().map(str::trim) {
            None | Some("") => &rightkit_account_client::WARD,
            Some(id) => rightkit_account_client::AppProfile::by_id(id)
                .ok_or_else(|| ServerError::Encoding("unknown APP_PROFILE value".to_owned()))?,
        };
        let jwt_secret = get("SYNC_JWT_SECRET").unwrap_or_default();
        let jwt_secret_previous = get("SYNC_JWT_SECRET_PREVIOUS").filter(|s| !s.is_empty());
        let allowed_apps: BTreeSet<String> = get("ALLOWED_APPS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        let single_owner = match get("DEPLOYMENT_MODE").as_deref().map(str::trim) {
            None | Some("") | Some("multi-tenant") => false,
            Some("single-owner") => true,
            Some(_) => {
                return Err(ServerError::Encoding(
                    "unknown DEPLOYMENT_MODE value".to_owned(),
                ))
            }
        };
        let paid_plan = matches!(get("CF_PLAN").as_deref().map(str::trim), Some("paid"));
        let default_max_push_ops = if paid_plan {
            MAX_BATCH
        } else if single_owner {
            SINGLE_OWNER_FREE_MAX_PUSH_OPS
        } else {
            DEFAULT_MAX_PUSH_OPS
        };
        let max_push_ops = get("MAX_SAVE_RECORDS")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(default_max_push_ops);
        let storage_cap_bytes = get("ACCOUNT_STORAGE_CAP_BYTES")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_STORAGE_CAP_BYTES);
        let file_cap_bytes = get("FILE_STORAGE_CAP_BYTES")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(DEFAULT_FILE_STORAGE_CAP_BYTES);
        let file_cap_count = get("FILE_STORAGE_CAP_COUNT")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(DEFAULT_FILE_CAP_COUNT);
        let file_class_ttl_ms = parse_class_ttls(get("FILE_CLASS_TTL_DAYS").as_deref())?;
        let blob_spill_bytes = get("BLOB_SPILL_BYTES")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(DEFAULT_BLOB_SPILL_BYTES);
        let web_origins = parse_web_origins(get("WEB_ORIGINS").as_deref(), single_owner);
        let owner_account_id = get("OWNER_ACCOUNT_ID")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let rate_limit_per_minute = get("RATE_LIMIT_PER_MINUTE")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(DEFAULT_RATE_LIMIT_PER_MINUTE);
        let recovery_app = get("RECOVERY_APP")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let enrolment_claim_secret = get("ENROLMENT_CLAIM_SECRET").filter(|s| !s.is_empty());
        let owner_root_sign_key = match get("OWNER_ROOT_SIGN_KEY")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
        {
            None => None,
            Some(raw) => {
                let decoded = decode_hash_hex(&raw).map_err(|_| {
                    ServerError::Encoding(
                        "OWNER_ROOT_SIGN_KEY must be 64 lower-case hex characters".to_owned(),
                    )
                })?;
                if !check_strict_ed25519_pubkey(&decoded) {
                    return Err(ServerError::Encoding(
                        "OWNER_ROOT_SIGN_KEY is not a valid canonical Ed25519 public key"
                            .to_owned(),
                    ));
                }
                Some(decoded)
            }
        };

        Ok(Self {
            jwt_secret,
            jwt_secret_previous,
            allowed_apps,
            web_origins,
            max_push_ops,
            storage_cap_bytes,
            file_cap_bytes,
            file_cap_count,
            file_class_ttl_ms,
            blob_spill_bytes,
            single_owner,
            owner_account_id,
            rate_limit_per_minute,
            recovery_app,
            enrolment_claim_secret,
            owner_root_sign_key,
            ticket_public_key: match get("ACCESS_TICKET_PUBLIC_KEY")
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
            {
                None => None,
                Some(raw) => Some(
                    decode_hash_hex(&raw)
                        .ok()
                        .filter(check_strict_ed25519_pubkey)
                        .ok_or_else(|| {
                            ServerError::refused(
                                503,
                                "config_error",
                                "ACCESS_TICKET_PUBLIC_KEY is not an Ed25519 public key in hex",
                            )
                        })?,
                ),
            },
            app,
        })
    }

    pub fn effective_max_push_ops(&self) -> usize {
        self.max_push_ops.clamp(1, MAX_BATCH)
    }
}
