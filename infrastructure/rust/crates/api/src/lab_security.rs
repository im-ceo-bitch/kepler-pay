//! T04: bounded fixture credentials, not OIDC, KYC or production authentication.
use crate::lab_api::{now, parse_hex};
use axum::http::{header, HeaderMap};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use spyderpay_domain::cards_payments::Scope;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

type Hmac256 = Hmac<Sha256>;
const OWNERS: [&str; 3] = ["virtual-alice", "virtual-bob", "virtual-merchant"];
const WINDOW: Duration = Duration::from_secs(60);
const MAX_REQUESTS: u16 = 120;
const MAX_LIFETIME: i64 = 3600;

#[derive(Clone)]
pub(crate) struct Sessions {
    tokens: [[u8; 32]; 3],
    expires: i64,
    deadline: Instant,
    windows: Arc<Mutex<[(Instant, u16); 3]>>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthError {
    Unauthorized,
    Limited,
    Unavailable,
}
fn mac(token: &[u8; 32], domain: &[u8]) -> Hmac256 {
    let mut m = Hmac256::new_from_slice(token).expect("fixed HMAC key size");
    m.update(domain);
    m
}
impl Sessions {
    pub(crate) fn new(
        key: [u8; 32],
        tokens: [[u8; 32]; 3],
        expires: i64,
    ) -> Result<Self, &'static str> {
        let current = now()?;
        let lifetime = expires
            .checked_sub(current)
            .filter(|n| (1..=MAX_LIFETIME).contains(n))
            .ok_or("invalid_lab_session_expiry")?;
        if key == [0; 32]
            || tokens.iter().any(|t| *t == [0; 32] || *t == key)
            || tokens[0] == tokens[1]
            || tokens[0] == tokens[2]
            || tokens[1] == tokens[2]
        {
            return Err("distinct_lab_secrets_required");
        }
        let start = Instant::now();
        let deadline = start
            .checked_add(Duration::from_secs(lifetime as u64))
            .ok_or("invalid_lab_session_expiry")?;
        Ok(Self {
            tokens,
            expires,
            deadline,
            windows: Arc::new(Mutex::new([(start, 0); 3])),
        })
    }
    pub(crate) fn active(&self) -> bool {
        now().is_ok_and(|t| t < self.expires) && Instant::now() < self.deadline
    }
    fn index(&self, headers: &HeaderMap) -> Option<usize> {
        if !self.active() {
            return None;
        }
        let all = headers.get_all(header::AUTHORIZATION);
        let mut values = all.iter();
        let candidate = parse_hex(values.next()?.to_str().ok()?.strip_prefix("Bearer ")?).ok()?;
        if values.next().is_some() {
            return None;
        }
        let tag = mac(&candidate, b"spyderpay-t04-lab-auth")
            .finalize()
            .into_bytes();
        let mut matched = None;
        for (i, t) in self.tokens.iter().enumerate() {
            if mac(t, b"spyderpay-t04-lab-auth").verify_slice(&tag).is_ok() {
                matched = Some(i);
            }
        }
        matched
    }
    pub(crate) fn scope(&self, headers: &HeaderMap) -> Option<Scope> {
        let i = self.index(headers)?;
        // Rotation invalidates pending approvals from the previous credential.
        let digest = mac(&self.tokens[i], b"spyderpay-t04-scope-id")
            .finalize()
            .into_bytes();
        let session = format!(
            "lab-t04-{}",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join("")
        );
        Some(Scope {
            tenant: "tenant-rust-lab".into(),
            owner: OWNERS[i].into(),
            session,
        })
    }
    pub(crate) fn admit(&self, headers: &HeaderMap) -> Result<(), AuthError> {
        let i = self.index(headers).ok_or(AuthError::Unauthorized)?;
        let mut windows = self.windows.lock().map_err(|_| AuthError::Unavailable)?;
        let slot = &mut windows[i];
        let current = Instant::now();
        if current.duration_since(slot.0) >= WINDOW {
            *slot = (current, 0);
        }
        if slot.1 >= MAX_REQUESTS {
            return Err(AuthError::Limited);
        }
        slot.1 += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn headers(n: u8) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            header::AUTHORIZATION,
            format!("Bearer {}", format!("{n:02x}").repeat(32))
                .parse()
                .unwrap(),
        );
        h
    }
    fn sessions() -> Sessions {
        Sessions::new([9; 32], [[1; 32], [2; 32], [3; 32]], now().unwrap() + 600).unwrap()
    }
    #[test]
    fn rejects_expired_excessive_and_duplicate_credentials() {
        let t = now().unwrap();
        for e in [t - 1, t, t + 7200] {
            assert!(Sessions::new([9; 32], [[1; 32], [2; 32], [3; 32]], e).is_err());
        }
        assert!(Sessions::new([9; 32], [[1; 32], [1; 32], [3; 32]], t + 600).is_err());
    }
    #[test]
    fn scopes_are_distinct_and_rotation_changes_session() {
        let s = sessions();
        assert_eq!(s.scope(&headers(1)).unwrap().owner, "virtual-alice");
        assert_eq!(s.scope(&headers(3)).unwrap().owner, "virtual-merchant");
        assert!(s.scope(&headers(4)).is_none());
        let rotated =
            Sessions::new([9; 32], [[4; 32], [2; 32], [3; 32]], now().unwrap() + 600).unwrap();
        assert_ne!(
            s.scope(&headers(1)).unwrap().session,
            rotated.scope(&headers(4)).unwrap().session
        );
        assert!(rotated.scope(&headers(1)).is_none());
    }
    #[test]
    fn limits_are_shared_and_isolated() {
        let s = sessions();
        for _ in 0..MAX_REQUESTS {
            assert_eq!(s.clone().admit(&headers(1)), Ok(()));
        }
        assert_eq!(s.admit(&headers(1)), Err(AuthError::Limited));
        assert_eq!(s.admit(&headers(2)), Ok(()));
    }
    #[test]
    fn duplicate_header_and_elapsed_deadline_are_rejected() {
        let mut s = sessions();
        let mut h = headers(1);
        h.append(
            header::AUTHORIZATION,
            headers(2)[header::AUTHORIZATION].clone(),
        );
        assert!(s.scope(&h).is_none());
        s.deadline = Instant::now();
        assert!(s.scope(&headers(1)).is_none());
    }
}
