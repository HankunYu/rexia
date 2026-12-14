//! The keys rexia's releases are signed with. CI signs each release's SHA256SUMS with
//! the release key, putting `rexia VERSION` in minisign's trusted comment. The backup
//! key is kept offline, so a lost or replaced release key can be rotated to it.
use minisign_verify::{PublicKey, Signature};

const KEYS: [&str; 2] = [
    // Release key, FA41E766411B74EF.
    "RWTvdBtBZudB+iwXajT41v6fl6qnpeNDspq6PFS9SaOaaunCpWdq6RzM",
    // Backup key, 3DA153A34BC47F38.
    "RWQ4f8RLo1OhPYJYWIRgIRTrgnEF2lgK/Dix4ofa5vjDi/5YjHxDGGHc",
];

/// A release's SHA256SUMS whose signature checked out, and the version it vouches for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verified {
    pub version: String,
    pub sums: String,
}

/// Check `signature` over `sums` against rexia's keys, and read the version from its
/// trusted comment.
pub fn verify(sums: &str, signature: &str) -> Result<Verified, String> {
    verify_with(&KEYS, sums, signature)
}

pub(super) fn verify_with(keys: &[&str], sums: &str, signature: &str) -> Result<Verified, String> {
    let signature = Signature::decode(signature)
        .map_err(|_| "The release's signature is unreadable.".to_owned())?;
    let signed = keys.iter().any(|key| {
        PublicKey::from_base64(key)
            .is_ok_and(|key| key.verify(sums.as_bytes(), &signature, false).is_ok())
    });
    if !signed {
        return Err("The release isn't signed with Rexia's key.".into());
    }
    let version = signature
        .trusted_comment()
        .strip_prefix("rexia ")
        .filter(|version| super::release::parse_version(version).is_some())
        .ok_or("The release's signature doesn't name a version.")?;
    Ok(Verified {
        version: version.to_owned(),
        sums: sums.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // A throwaway key pair made with `minisign -G -W`, and a signature it made over
    // SUMS with `minisign -S -t "rexia 0.2.0"`.
    const TEST_KEY: &str = "RWR50q9vOAVFnGWgw9uzUE1+EFxr4/U3cUntcYhsae0YJr+1/Q+/BGId";
    const SUMS: &str = include_str!("testdata/SHA256SUMS");
    const SIGNATURE: &str = include_str!("testdata/SHA256SUMS.minisig");

    #[test]
    fn signed_sums_give_their_version() {
        let verified = verify_with(&[TEST_KEY], SUMS, SIGNATURE).unwrap();
        assert_eq!(verified.version, "0.2.0");
        assert_eq!(verified.sums, SUMS);
    }

    #[test]
    fn changed_sums_and_other_keys_are_refused() {
        let changed = SUMS.replacen('a', "b", 1);
        assert!(verify_with(&[TEST_KEY], &changed, SIGNATURE).is_err());
        assert!(verify(SUMS, SIGNATURE).is_err());
        assert!(verify_with(&[TEST_KEY], SUMS, "not a signature").is_err());
    }
}
