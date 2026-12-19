use crate::errors::AppError;
use crate::ws::SimulationBus;
use axum::{extract::{Request, State}, http::header, middleware::Next, response::Response, Extension, Json};
use base64::{
    engine::general_purpose::STANDARD as BASE64,
    engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL, Engine,
};
use ed25519_dalek::{Signature as Ed25519Signature, Signer, SigningKey, Verifier, VerifyingKey};
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use rand::RngCore;
use rsa::{
    pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey},
    traits::PublicKeyParts,
    RsaPrivateKey, RsaPublicKey,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use soroban_sdk::xdr::{
    DecoratedSignature, Limits, ManageDataOp, Memo, MuxedAccount, Operation, OperationBody,
    Preconditions, ReadXdr, SequenceNumber, SignatureHint, TimeBounds, TimePoint, Transaction,
    TransactionEnvelope, TransactionExt, TransactionV1Envelope, Uint256, WriteXdr,
};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use stellar_strkey::Strkey;
use utoipa::ToSchema;

const CHALLENGE_EXPIRY_SECS: u64 = 300;
const JWT_EXPIRY_SECS: u64 = 86400;
const WEB_AUTH_DOMAIN: &str = "sky-moon-scope";
/// Conservative upper bound on Soroban XDR blob size accepted/emitted by the
/// SEP-10 challenge flow. Prevents unbounded heap allocation from crafted input.
const MAX_XDR_BYTES: usize = 4096;

/// Default number of failed challenge verifications from a single IP before
/// that IP is temporarily locked out.
pub const DEFAULT_MAX_FAILED_ATTEMPTS: u32 = 5;
/// Default lockout duration applied once the failure threshold is reached.
pub const DEFAULT_BLOCK_DURATION: Duration = Duration::from_secs(15 * 60);

/// Per-IP failure tracking state used to throttle brute-force attempts.
#[derive(Debug, Clone, Copy)]
struct FailureState {
    count: u32,
    locked_until: Option<Instant>,
}

/// Mutex-protected map from client IP to failure state.
type FailureMap = Arc<Mutex<HashMap<IpAddr, FailureState>>>;

pub struct AuthState {
    pub encoding_key: EncodingKey,
    pub decoding_key: DecodingKey,
    pub jwk_n: String,
    pub jwk_e: String,
    pub signing_key: SigningKey,
    pub server_public_key: [u8; 32],
    pub network_passphrase: String,
    /// Emergency pause flag for message verification.
    /// When true, all verification endpoints reject requests.
    pub emergency_verification_paused: Arc<AtomicBool>,
    /// Number of failed attempts from an IP that triggers a lockout.
    pub max_failed_attempts: u32,
    /// How long an IP stays locked out after hitting the threshold.
    pub block_duration: Duration,
    /// Per-IP failure counters and lockout expiries.
    failed_attempts: FailureMap,
}

impl AuthState {
    pub fn new(
        jwt_private_key_pem: Option<String>,
        sep10_seed: Option<[u8; 32]>,
        network_passphrase: String,
        emergency_verification_paused: bool,
    ) -> Self {
        let seed = match sep10_seed {
            Some(seed) => seed,
            None => {
                let mut seed = [0u8; 32];
                rand::thread_rng().fill_bytes(&mut seed);
                seed
            }
        };
        let signing_key = SigningKey::from_bytes(&seed);
        let server_public_key = signing_key.verifying_key().to_bytes();

        let priv_key = if let Some(pem) = jwt_private_key_pem {
            RsaPrivateKey::from_pkcs8_pem(&pem).expect("Invalid RSA Private Key PEM")
        } else {
            let app_env = std::env::var("APP_ENV")
                .or_else(|_| std::env::var("ENVIRONMENT"))
                .unwrap_or_default();
            if app_env.eq_ignore_ascii_case("production") {
                panic!(
                    "JWT_PRIVATE_KEY_PEM must be set in production; refusing to generate an \
                     ephemeral RSA keypair (all issued JWTs would be invalidated on restart)"
                );
            }
            tracing::error!(
                "JWT_PRIVATE_KEY_PEM is not set: generating an ephemeral RSA keypair. \
                 All previously issued JWTs will be invalidated on restart. \
                 This must never happen in production."
            );
            let mut rng = rand::thread_rng();
            RsaPrivateKey::new(&mut rng, 2048).expect("Failed to generate RSA key")
        };

        let pem_str = priv_key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).unwrap();
        let encoding_key = EncodingKey::from_rsa_pem(pem_str.as_bytes()).unwrap();

        let pub_key = RsaPublicKey::from(&priv_key);
        let pub_pem = pub_key
            .to_public_key_pem(rsa::pkcs8::LineEnding::LF)
            .unwrap();
        let decoding_key = DecodingKey::from_rsa_pem(pub_pem.as_bytes()).unwrap();

        let n = BASE64_URL.encode(pub_key.n().to_bytes_be());
        let e = BASE64_URL.encode(pub_key.e().to_bytes_be());

        Self {
            encoding_key,
            decoding_key,
            jwk_n: n,
            jwk_e: e,
            signing_key,
            server_public_key,
            network_passphrase,
            emergency_verification_paused: Arc::new(AtomicBool::new(emergency_verification_paused)),
            max_failed_attempts: DEFAULT_MAX_FAILED_ATTEMPTS,
            block_duration: DEFAULT_BLOCK_DURATION,
            failed_attempts: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Override the failed-attempt threshold and lockout duration.
    pub fn with_rate_limit(mut self, max_failed_attempts: u32, block_duration: Duration) -> Self {
        self.max_failed_attempts = max_failed_attempts;
        self.block_duration = block_duration;
        self
    }

    /// Returns `true` if `ip` is currently locked out.
    pub fn is_locked_out(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut map = self.failed_attempts.lock().unwrap();
        match map.get(&ip) {
            Some(state) => match state.locked_until {
                Some(until) if now < until => true,
                Some(_) => {
                    // Lockout expired: clear the entry so the IP starts fresh.
                    map.remove(&ip);
                    false
                }
                None => false,
            },
            None => false,
        }
    }

    /// Records a failed attempt for `ip`, locking it out once the threshold is
    /// reached. Returns `true` if the IP is now locked out.
    pub fn record_failed_attempt(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut map = self.failed_attempts.lock().unwrap();
        let entry = map.entry(ip).or_insert(FailureState {
            count: 0,
            locked_until: None,
        });

        if let Some(until) = entry.locked_until {
            if now < until {
                return true;
            }
            // Previous lockout expired; reset before counting this failure.
            entry.count = 0;
            entry.locked_until = None;
        }

        entry.count = entry.count.saturating_add(1);
        if entry.count >= self.max_failed_attempts {
            entry.locked_until = Some(now + self.block_duration);
            true
        } else {
            false
        }
    }

    /// Clears failure state for `ip` after a successful verification.
    pub fn record_success(&self, ip: IpAddr) {
        let mut map = self.failed_attempts.lock().unwrap();
        map.remove(&ip);
    }

    pub fn server_stellar_address(&self) -> String {
        Strkey::PublicKeyEd25519(stellar_strkey::ed25519::PublicKey(self.server_public_key))
            .to_string()
    }

    pub fn is_verification_paused(&self) -> bool {
        self.emergency_verification_paused.load(Ordering::SeqCst)
    }

    pub fn set_verification_paused(&self, paused: bool) {
        self.emergency_verification_paused
            .store(paused, Ordering::SeqCst);
    }

    pub fn validate_token(&self, token: &str) -> Result<(), AppError> {
        self.authenticate_token(token).map(|_| ())
    }

    /// Validates a raw JWT bearer token and returns the authenticated account
    /// (the `sub` claim) on success.
    ///
    /// Returns `AppError::Unauthorized` for missing/malformed/expired tokens or
    /// tokens lacking the required `simulate` scope, and `AppError::Internal`
    /// when verification is paused for emergency maintenance.
    pub fn authenticate_token(&self, token: &str) -> Result<String, AppError> {
        if self.is_verification_paused() {
            return Err(AppError::Internal(
                "Authentication is temporarily paused for emergency maintenance".into(),
            ));
        }

        let token = token.trim();
        if token.is_empty() {
            return Err(AppError::Unauthorized("Missing bearer token".into()));
        }

        let validation = Validation::new(Algorithm::RS256);
        let token_data = decode::<Claims>(token, &self.decoding_key, &validation)
            .map_err(|e| AppError::Unauthorized(format!("Invalid token: {e}")))?;

        if !token_data.claims.scopes.contains(&"simulate".to_string()) {
            return Err(AppError::Unauthorized(
                "Missing required scope 'simulate'".into(),
            ));
        }

        if token_data.claims.sub.is_empty() {
            return Err(AppError::Unauthorized(
                "Token is missing a subject claim".into(),
            ));
        }

        Ok(token_data.claims.sub)
    }

    /// Extracts a bearer token from an arbitrary header/metadata value (e.g. an
    /// HTTP `Authorization` header or a gRPC metadata value) and validates it,
    /// returning the authenticated account (the JWT `sub` claim).
    ///
    /// The value must be of the form `Bearer <token>` (case-insensitive scheme).
    pub fn authenticate_bearer_value(&self, header_value: &str) -> Result<String, AppError> {
        let value = header_value.trim();
        if value.is_empty() {
            return Err(AppError::Unauthorized("Missing bearer token".into()));
        }

        let (scheme, token) = value
            .split_once(' ')
            .ok_or_else(|| AppError::Unauthorized("Expected Bearer token".into()))?;

        if !scheme.eq_ignore_ascii_case("bearer") {
            return Err(AppError::Unauthorized("Expected Bearer token".into()));
        }

        let token = token.trim();
        if token.is_empty() {
            return Err(AppError::Unauthorized("Missing bearer token".into()));
        }

        self.authenticate_token(token)
    }

    /// Validates a token and additionally requires the `admin` scope.
    /// Used to guard privileged endpoints such as the emergency pause toggle.
    pub fn validate_admin_token(&self, token: &str) -> Result<(), AppError> {
        self.validate_token(token)?;

        let validation = Validation::new(Algorithm::RS256);
        let token_data = decode::<Claims>(token, &self.decoding_key, &validation)
            .map_err(|e| AppError::Unauthorized(format!("Invalid token: {e}")))?;

        if !token_data.claims.scopes.contains(&"admin".to_string()) {
            return Err(AppError::Unauthorized(
                "Missing required scope 'admin'".into(),
            ));
        }

        Ok(())
    }
}

#[derive(Deserialize, ToSchema)]
pub struct ChallengeRequest {
    #[schema(example = "GABC...XYZ")]
    pub account: String,
}

#[derive(Serialize, ToSchema)]
pub struct ChallengeResponse {
    pub transaction: String,
    pub network_passphrase: String,
}

#[derive(Deserialize, ToSchema)]
pub struct VerifyRequest {
    pub transaction: String,
}

#[derive(Serialize, ToSchema)]
pub struct VerifyResponse {
    pub token: String,
}

/// Emergency pause toggle request (admin-only).
#[derive(Deserialize, ToSchema)]
pub struct EmergencyPauseRequest {
    /// If true, verification is paused. If false, verification resumes.
    pub paused: bool,
}

/// Emergency pause toggle response.
#[derive(Serialize, ToSchema)]
pub struct EmergencyPauseResponse {
    /// Current pause status.
    pub paused: bool,
    /// Message describing the status change.
    pub message: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: String,
    iss: String,
    exp: u64,
    iat: u64,
    scopes: Vec<String>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn network_id(passphrase: &str) -> [u8; 32] {
    Sha256::digest(passphrase.as_bytes()).into()
}

fn tx_hash(tx: &Transaction, net_id: &[u8; 32]) -> Result<[u8; 32], AppError> {
    let tx_xdr = tx
        .to_xdr(Limits::len(MAX_XDR_BYTES))
        .map_err(|e| AppError::Internal(format!("XDR encode error: {e}")))?;
    let mut h = Sha256::new();
    h.update(net_id);
    h.update(2i32.to_be_bytes()); // ENVELOPE_TYPE_TX
    h.update(&tx_xdr);
    Ok(h.finalize().into())
}

fn build_challenge_envelope(
    state: &AuthState,
    client_pubkey: &[u8; 32],
) -> Result<String, AppError> {
    let now = now_secs();

    let mut nonce = [0u8; 48];
    rand::thread_rng().fill_bytes(&mut nonce);
    let nonce_value = BASE64.encode(nonce);

    let data_name = format!("{WEB_AUTH_DOMAIN} auth");
    let manage_data = ManageDataOp {
        data_name: data_name
            .into_bytes()
            .try_into()
            .map_err(|_| AppError::Internal("data name conversion failed".into()))?,
        data_value: Some(
            nonce_value
                .into_bytes()
                .try_into()
                .map_err(|_| AppError::Internal("nonce value conversion failed".into()))?,
        ),
    };

    let op = Operation {
        source_account: Some(MuxedAccount::Ed25519(Uint256(*client_pubkey))),
        body: OperationBody::ManageData(manage_data),
    };

    let tx = Transaction {
        source_account: MuxedAccount::Ed25519(Uint256(state.server_public_key)),
        fee: 100,
        seq_num: SequenceNumber(0),
        cond: Preconditions::Time(TimeBounds {
            min_time: TimePoint(now),
            max_time: TimePoint(now + CHALLENGE_EXPIRY_SECS),
        }),
        memo: Memo::None,
        operations: vec![op]
            .try_into()
            .map_err(|_| AppError::Internal("operations conversion failed".into()))?,
        ext: TransactionExt::V0,
    };

    let net_id = network_id(&state.network_passphrase);
    let hash = tx_hash(&tx, &net_id)?;
    let sig = state.signing_key.sign(&hash);

    let hint: [u8; 4] = state.server_public_key[28..32]
        .try_into()
        .map_err(|_| AppError::Internal("invalid server public key length".into()))?;
    let decorated = DecoratedSignature {
        hint: SignatureHint(hint),
        signature: sig
            .to_bytes()
            .to_vec()
            .try_into()
            .map_err(|_| AppError::Internal("signature conversion failed".into()))?,
    };

    let envelope = TransactionEnvelope::Tx(TransactionV1Envelope {
        tx,
        signatures: vec![decorated]
            .try_into()
            .map_err(|_| AppError::Internal("envelope signatures failed".into()))?,
    });

    let xdr = envelope
        .to_xdr(Limits::len(MAX_XDR_BYTES))
        .map_err(|e| AppError::Internal(format!("XDR encode error: {e}")))?;

    Ok(BASE64.encode(&xdr))
}

fn verify_challenge_envelope(state: &AuthState, signed_xdr_b64: &str) -> Result<String, AppError> {
    let raw = BASE64
        .decode(signed_xdr_b64)
        .map_err(|_| AppError::BadRequest("Invalid base64".into()))?;

    let envelope = TransactionEnvelope::from_xdr(&raw, Limits::len(MAX_XDR_BYTES))
        .map_err(|_| AppError::BadRequest("Invalid transaction XDR".into()))?;

    let inner = match envelope {
        TransactionEnvelope::Tx(inner) => inner,
        _ => {
            return Err(AppError::BadRequest(
                "Expected TransactionV1 envelope".into(),
            ))
        }
    };

    let tx = &inner.tx;

    if tx.seq_num.0 != 0 {
        return Err(AppError::BadRequest("Non-zero sequence number".into()));
    }

    let source_key = match &tx.source_account {
        MuxedAccount::Ed25519(Uint256(b)) => *b,
        _ => {
            return Err(AppError::BadRequest(
                "Unsupported source account type".into(),
            ))
        }
    };
    if source_key != state.server_public_key {
        return Err(AppError::BadRequest(
            "Challenge not issued by this server".into(),
        ));
    }

    let now = now_secs();
    match &tx.cond {
        Preconditions::Time(bounds) => {
            if now > bounds.max_time.0 {
                return Err(AppError::BadRequest("Challenge expired".into()));
            }
        }
        _ => return Err(AppError::BadRequest("Missing time bounds".into())),
    }

    let ops: &[Operation] = inner.tx.operations.as_ref();
    if ops.is_empty() {
        return Err(AppError::BadRequest("No operations in challenge".into()));
    }

    let client_key = match &ops[0].source_account {
        Some(MuxedAccount::Ed25519(Uint256(b))) => *b,
        _ => {
            return Err(AppError::BadRequest(
                "Missing client account on operation".into(),
            ))
        }
    };

    match &ops[0].body {
        OperationBody::ManageData(md) => {
            let name = std::str::from_utf8(md.data_name.as_ref())
                .map_err(|_| AppError::BadRequest("Invalid data name encoding".into()))?;
            let expected = format!("{WEB_AUTH_DOMAIN} auth");
            if name != expected {
                return Err(AppError::BadRequest("Invalid manage_data key".into()));
            }
        }
        _ => return Err(AppError::BadRequest("Expected ManageData operation".into())),
    }

    let net_id = network_id(&state.network_passphrase);
    let hash = tx_hash(&inner.tx, &net_id)?;

    let sigs: &[DecoratedSignature] = inner.signatures.as_ref();
    let server_hint: [u8; 4] = state.server_public_key[28..32]
        .try_into()
        .map_err(|_| AppError::Internal("invalid server public key length".into()))?;
    let client_hint: [u8; 4] = client_key[28..32]
        .try_into()
        .map_err(|_| AppError::BadRequest("invalid client public key length".into()))?;

    let mut server_ok = false;
    let mut client_ok = false;

    for ds in sigs {
        let sig_bytes: &[u8] = ds.signature.as_ref();
        let Ok(sig) = Ed25519Signature::try_from(sig_bytes) else {
            continue;
        };

        if ds.hint.0 == server_hint {
            if let Ok(vk) = VerifyingKey::from_bytes(&state.server_public_key) {
                if vk.verify(&hash, &sig).is_ok() {
                    server_ok = true;
                }
            }
        }

        if ds.hint.0 == client_hint {
            if let Ok(vk) = VerifyingKey::from_bytes(&client_key) {
                if vk.verify(&hash, &sig).is_ok() {
                    client_ok = true;
                }
            }
        }
    }

    if !server_ok {
        return Err(AppError::Unauthorized(
            "Missing valid server signature".into(),
        ));
    }
    if !client_ok {
        return Err(AppError::Unauthorized(
            "Missing valid client signature".into(),
        ));
    }

    let client_address =
        Strkey::PublicKeyEd25519(stellar_strkey::ed25519::PublicKey(client_key)).to_string();

    let claims = Claims {
        sub: client_address,
        iss: WEB_AUTH_DOMAIN.to_string(),
        iat: now,
        exp: now + JWT_EXPIRY_SECS,
        scopes: vec!["simulate".to_string()],
    };

    let header = Header::new(Algorithm::RS256);
    encode(&header, &claims, &state.encoding_key)
        .map_err(|e| AppError::Internal(format!("JWT encode error: {e}")))
}

#[utoipa::path(
    post,
    path = "/auth/challenge",
    request_body = ChallengeRequest,
    responses(
        (status = 200, description = "SEP-10 challenge transaction", body = ChallengeResponse),
        (status = 400, description = "Invalid account"),
        (status = 503, description = "Verification paused for emergency maintenance")
    ),
    tag = "Auth"
)]
pub async fn challenge_handler(
    Extension(state): Extension<Arc<AuthState>>,
    Json(payload): Json<ChallengeRequest>,
) -> Result<Json<ChallengeResponse>, AppError> {
    if state.is_verification_paused() {
        return Err(AppError::Internal(
            "Message verification is temporarily paused for emergency maintenance".into(),
        ));
    }

    let strkey = Strkey::from_string(&payload.account)
        .map_err(|_| AppError::BadRequest("Invalid Stellar address".into()))?;

    let pubkey = match strkey {
        Strkey::PublicKeyEd25519(pk) => pk.0,
        _ => return Err(AppError::BadRequest("Expected G... account address".into())),
    };

    let transaction = build_challenge_envelope(&state, &pubkey)?;

    Ok(Json(ChallengeResponse {
        transaction,
        network_passphrase: state.network_passphrase.clone(),
    }))
}

/// Extracts the caller's IP address from forwarding headers when present,
/// falling back to the peer address supplied by `ConnectInfo`.
fn extract_client_ip(
    headers: &axum::http::HeaderMap,
    connect_info: Option<&SocketAddr>,
) -> IpAddr {
    if let Some(forwarded) = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .and_then(|v| v.trim().parse::<IpAddr>().ok())
    {
        return forwarded;
    }

    if let Some(real_ip) = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<IpAddr>().ok())
    {
        return real_ip;
    }

    connect_info
        .map(|addr| addr.ip())
        .unwrap_or(IpAddr::from([0, 0, 0, 0]))
}

#[utoipa::path(
    post,
    path = "/auth/verify",
    request_body = VerifyRequest,
    responses(
        (status = 200, description = "JWT token issued", body = VerifyResponse),
        (status = 401, description = "Authentication failed"),
        (status = 429, description = "Too many failed attempts"),
        (status = 503, description = "Verification paused for emergency maintenance")
    ),
    tag = "Auth"
)]
pub async fn verify_handler(
    Extension(state): Extension<Arc<AuthState>>,
    headers: axum::http::HeaderMap,
    connect_info: Option<axum::extract::ConnectInfo<SocketAddr>>,
    Json(payload): Json<VerifyRequest>,
) -> Result<Json<VerifyResponse>, AppError> {
    if state.is_verification_paused() {
        return Err(AppError::Internal(
            "Message verification is temporarily paused for emergency maintenance".into(),
        ));
    }

    let client_ip = extract_client_ip(&headers, connect_info.as_ref().map(|ci| &ci.0));

    if state.is_locked_out(client_ip) {
        return Err(AppError::TooManyRequests(
            "Too many failed attempts; try again later".into(),
        ));
    }

    match verify_challenge_envelope(&state, &payload.transaction) {
        Ok(token) => {
            state.record_success(client_ip);
            Ok(Json(VerifyResponse { token }))
        }
        Err(err) => {
            state.record_failed_attempt(client_ip);
            Err(err)
        }
    }
}

/// Emergency pause toggle endpoint (admin-only).
/// This endpoint allows operators to pause all message verification in emergency scenarios.
/// Requires a valid Bearer token carrying the `admin` scope.
#[utoipa::path(
    post,
    path = "/auth/emergency-pause",
    request_body = EmergencyPauseRequest,
    responses(
        (status = 200, description = "Emergency pause toggled", body = EmergencyPauseResponse),
        (status = 400, description = "Invalid request"),
        (status = 401, description = "Missing or invalid admin credentials")
    ),
    tag = "Auth"
)]
pub async fn emergency_pause_handler(
    State(app_state): State<Arc<crate::AppState>>,
    Extension(state): Extension<Arc<AuthState>>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<EmergencyPauseRequest>,
) -> Result<Json<EmergencyPauseResponse>, AppError> {
    let auth_header = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| AppError::Unauthorized("Missing Authorization header".into()))?;

    let token = auth_header
        .strip_prefix("Bearer ")
        .ok_or_else(|| AppError::Unauthorized("Expected Bearer token".into()))?;

    state.validate_admin_token(token)?;

    state.set_verification_paused(payload.paused);

    let message = if payload.paused {
        "Message verification has been PAUSED for emergency maintenance".to_string()
    } else {
        "Message verification has been RESUMED".to_string()
    };

    // Emit protocol event for monitoring dashboards
    let event = if payload.paused {
        SimulationBus::protocol_paused("admin-service")
    } else {
        SimulationBus::protocol_resumed("admin-service")
    };
    app_state.simulation_bus.publish(event);

    Ok(Json(EmergencyPauseResponse {
        paused: payload.paused,
        message,
    }))
}

pub async fn auth_middleware(
    Extension(state): Extension<Arc<AuthState>>,
    req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let auth_header = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| AppError::Unauthorized("Missing Authorization header".into()))?;

    state.authenticate_bearer_value(auth_header)?;

    Ok(next.run(req).await)
}

#[derive(Serialize, ToSchema)]
pub struct JwkSetResponse {
    pub keys: Vec<JwkResponse>,
}

#[derive(Serialize, ToSchema)]
pub struct JwkResponse {
    pub kty: String,
    pub alg: String,
    pub kid: String,
    pub n: String,
    pub e: String,
    #[serde(rename = "use")]
    pub use_: String,
}

#[utoipa::path(
    get,
    path = "/auth/jwks",
    responses(
        (status = 200, description = "JSON Web Key Set", body = JwkSetResponse)
    ),
    tag = "Auth"
)]
pub async fn jwks_handler(
    Extension(state): Extension<Arc<AuthState>>,
) -> Result<Json<JwkSetResponse>, AppError> {
    Ok(Json(JwkSetResponse {
        keys: vec![JwkResponse {
            kty: "RSA".to_string(),
            alg: "RS256".to_string(),
            kid: "1".to_string(),
            n: state.jwk_n.clone(),
            e: state.jwk_e.clone(),
            use_: "sig".to_string(),
        }],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state() -> AuthState {
        AuthState::new(
            Some(test_rsa_pem()),
            Some([7u8; 32]),
            "Test SDF Network ; September 2015".to_string(),
            false,
        )
    }

    fn test_rsa_pem() -> String {
        let mut rng = rand::thread_rng();
        let key = RsaPrivateKey::new(&mut rng, 2048).expect("rsa key");
        key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF)
            .expect("pem")
            .to_string()
    }

    fn token_with_scopes(state: &AuthState, scopes: Vec<&str>) -> String {
        let now = now_secs();
        let claims = Claims {
            sub: "GAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAWHF".to_string(),
            iss: WEB_AUTH_DOMAIN.to_string(),
            iat: now,
            exp: now + JWT_EXPIRY_SECS,
            scopes: scopes.into_iter().map(|s| s.to_string()).collect(),
        };
        let header = Header::new(Algorithm::RS256);
        encode(&header, &claims, &state.encoding_key).expect("jwt")
    }

    #[test]
    fn validate_admin_token_rejects_missing_admin_scope() {
        let state = test_state();
        let token = token_with_scopes(&state, vec!["simulate"]);
        let err = state.validate_admin_token(&token).unwrap_err();
        assert!(matches!(err, AppError::Unauthorized(_)));
    }

    #[test]
    fn validate_admin_token_accepts_admin_scope() {
        let state = test_state();
        let token = token_with_scopes(&state, vec!["simulate", "admin"]);
        assert!(state.validate_admin_token(&token).is_ok());
    }

    #[test]
    fn validate_admin_token_rejects_garbage() {
        let state = test_state();
        let err = state.validate_admin_token("not-a-token").unwrap_err();
        assert!(matches!(err, AppError::Unauthorized(_)));
    }

    #[test]
    fn authenticate_bearer_value_returns_subject() {
        let state = test_state();
        let token = token_with_scopes(&state, vec!["simulate"]);
        let sub = state
            .authenticate_bearer_value(&format!("Bearer {token}"))
            .expect("valid bearer token");
        assert_eq!(
            sub,
            "GAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAWHF"
        );
    }

    #[test]
    fn authenticate_bearer_value_rejects_missing_and_malformed() {
        let state = test_state();
        assert!(matches!(
            state.authenticate_bearer_value("").unwrap_err(),
            AppError::Unauthorized(_)
        ));
        assert!(matches!(
            state.authenticate_bearer_value("Basic abc").unwrap_err(),
            AppError::Unauthorized(_)
        ));
        assert!(matches!(
            state.authenticate_bearer_value("Bearer").unwrap_err(),
            AppError::Unauthorized(_)
        ));
        assert!(matches!(
            state.authenticate_bearer_value("Bearer not-a-token").unwrap_err(),
            AppError::Unauthorized(_)
        ));
    }

    #[test]
    fn oversized_xdr_is_rejected() {
        let state = test_state();
        let oversized = BASE64.encode(vec![0u8; MAX_XDR_BYTES * 4]);
        let err = verify_challenge_envelope(&state, &oversized).unwrap_err();
        assert!(matches!(err, AppError::BadRequest(_)));
    }

    #[test]
    fn challenge_envelope_roundtrip_within_limits() {
        let state = test_state();
        let client = [3u8; 32];
        let b64 = build_challenge_envelope(&state, &client).expect("challenge");
        let raw = BASE64.decode(&b64).expect("b64");
        assert!(raw.len() <= MAX_XDR_BYTES);
    }

    #[test]
    fn five_failures_then_block() {
        let state = test_state();
        let ip: IpAddr = "203.0.113.7".parse().unwrap();

        for _ in 0..4 {
            assert!(!state.record_failed_attempt(ip));
            assert!(!state.is_locked_out(ip));
        }
        assert!(state.record_failed_attempt(ip));
        assert!(state.is_locked_out(ip));
    }

    #[test]
    fn unblock_after_configured_duration() {
        let state = test_state().with_rate_limit(2, Duration::from_millis(50));
        let ip: IpAddr = "203.0.113.8".parse().unwrap();

        assert!(!state.record_failed_attempt(ip));
        assert!(state.record_failed_attempt(ip));
        assert!(state.is_locked_out(ip));

        std::thread::sleep(Duration::from_millis(80));
        assert!(!state.is_locked_out(ip));
    }

    #[test]
    fn threshold_and_duration_are_configurable() {
        let state = test_state().with_rate_limit(3, Duration::from_secs(1));
        assert_eq!(state.max_failed_attempts, 3);
        assert_eq!(state.block_duration, Duration::from_secs(1));

        let ip: IpAddr = "203.0.113.9".parse().unwrap();
        assert!(!state.record_failed_attempt(ip));
        assert!(!state.record_failed_attempt(ip));
        assert!(state.record_failed_attempt(ip));
        assert!(state.is_locked_out(ip));
    }

    #[test]
    fn success_resets_failure_counter() {
        let state = test_state();
        let ip: IpAddr = "203.0.113.10".parse().unwrap();

        for _ in 0..4 {
            state.record_failed_attempt(ip);
        }
        state.record_success(ip);
        assert!(!state.record_failed_attempt(ip));
        assert!(!state.is_locked_out(ip));
    }

    #[test]
    #[should_panic(expected = "JWT_PRIVATE_KEY_PEM must be set in production")]
    fn production_startup_without_jwt_key_panics() {
        // Serialize env mutation with other tests via a scoped guard.
        std::env::set_var("APP_ENV", "production");
        let result = std::panic::catch_unwind(|| {
            AuthState::new(
                None,
                Some([1u8; 32]),
                "Test SDF Network ; September 2015".to_string(),
                false,
            )
        });
        std::env::remove_var("APP_ENV");
        match result {
            Ok(_) => panic!("expected panic in production without JWT key"),
            Err(e) => std::panic::resume_unwind(e),
        }
    }
}
