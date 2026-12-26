//! A release can carry the local source adapted by this build of Refine.
//! The game database still goes through normal verification. Never consult
//! files on the user's system for cached data or fill a cache at runtime.

use std::borrow::Cow;

use refine_core::ad::{
    AData, AFingerprint, AdaptedDataCacher, AdaptedDataCacherCore,
    err::{AdcLoadError, AdcWriteError},
};
use sha2::{Digest, Sha256};

#[derive(Debug)]
struct Packed(Cow<'static, [u8]>);

pub(super) fn bundled() -> Option<AdaptedDataCacher> {
    #[cfg(rufa_bundled_local)]
    const DATA: Option<&[u8]> = Some(include_bytes!(env!("RUFA_LOCAL_SOURCE")));
    #[cfg(not(rufa_bundled_local))]
    const DATA: Option<&[u8]> = None;
    DATA.map(|bytes| Packed(Cow::Borrowed(bytes)).into())
}

fn version() -> String {
    format!(
        "local-{}-{}",
        crate::PYFA_BUILD.eve_db_sha256,
        option_env!("RUFA_LOCAL_INPUTS").unwrap_or("test")
    )
}

impl AdaptedDataCacherCore for Packed {
    fn get_cacher_version(&self) -> String {
        version()
    }

    fn load_from_cache(&self, fingerprint: &AFingerprint) -> Result<AData, AdcLoadError> {
        fn invalid(reason: &'static str) -> AdcLoadError {
            AdcLoadError::DataRead(std::io::Error::other(reason).into())
        }

        let (hash, compressed) = self
            .0
            .split_at_checked(32)
            .ok_or_else(|| invalid("missing local source digest"))?;
        if hash != &Sha256::digest(compressed)[..] {
            return Err(invalid("damaged local source"));
        }
        let bytes = zstd::bulk::decompress(compressed, 1024 * 1024)
            .map_err(|error| AdcLoadError::DataRead(error.into()))?;
        let (key, payload) = postcard::take_from_bytes::<&str>(&bytes)
            .map_err(|_| invalid("missing local source fingerprint"))?;
        if key != fingerprint.get_str() {
            return Err(AdcLoadError::FingerprintMismatch(
                AFingerprint::from_string(key.to_owned()),
            ));
        }
        postcard::from_bytes(payload).map_err(|_| invalid("invalid local source"))
    }

    fn write_cache(&self, _: &AData, _: AFingerprint) -> Result<(), AdcWriteError> {
        // Refine has already regenerated the source. Keep it in memory.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refine_data::{LocalProfile, Selection, Snapshot, prepare_with_cache};
    use refine_core::src::SrcOrigin;
    use std::{
        env,
        path::PathBuf,
        sync::{Arc, OnceLock},
    };

    #[derive(Debug, Default, Clone)]
    struct Record(Arc<OnceLock<Vec<u8>>>);

    impl AdaptedDataCacherCore for Record {
        fn get_cacher_version(&self) -> String {
            version()
        }

        fn load_from_cache(&self, _: &AFingerprint) -> Result<AData, AdcLoadError> {
            Err(AdcLoadError::FingerprintRead(
                std::io::Error::other("fresh build").into(),
            ))
        }

        fn write_cache(
            &self,
            data: &AData,
            fingerprint: AFingerprint,
        ) -> Result<(), AdcWriteError> {
            let plain = postcard::to_allocvec(&(fingerprint.get_str(), data)).unwrap();
            let compressed = zstd::bulk::compress(&plain, 18).unwrap();
            let mut bytes = Sha256::digest(&compressed).to_vec();
            bytes.extend(compressed);
            self.0.set(bytes).unwrap();
            Ok(())
        }
    }

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn round_trip_local_source() {
        let path = PathBuf::from(env::var_os("RUFA_EVE_DB").unwrap());
        let db = crate::catalog::open_verified(&path).unwrap();
        let snapshot = Snapshot::load(&db).unwrap();
        let prepare = |cache: AdaptedDataCacher| {
            let result =
                prepare_with_cache(&snapshot, Selection::Local(LocalProfile::All), Some(&cache))
                    .unwrap();
            result.source.raw().get_origin().clone()
        };
        let recorder = Record::default();
        assert!(matches!(
            prepare(recorder.clone().into()),
            SrcOrigin::Generated(_)
        ));
        let bytes = recorder.0.get().unwrap();
        let cache = Packed(Cow::Owned(bytes.clone()));
        let SrcOrigin::Cached(id) = prepare(AdaptedDataCacher::new(cache)) else {
            panic!("packaged source was regenerated")
        };
        let expected = AFingerprint::from_string(id);
        assert!(matches!(
            Packed(Cow::Owned(bytes.clone()))
                .load_from_cache(&AFingerprint::from_string("different inputs".into())),
            Err(AdcLoadError::FingerprintMismatch(_))
        ));
        for index in [0, 31, 32, bytes.len() / 2, bytes.len() - 1] {
            let mut bad = bytes.clone();
            bad[index] ^= 1;
            assert!(Packed(Cow::Owned(bad)).load_from_cache(&expected).is_err());
            assert!(
                Packed(Cow::Owned(bytes[..index].to_vec()))
                    .load_from_cache(&expected)
                    .is_err()
            );
        }
        assert!(matches!(
            prepare(Packed(Cow::Borrowed(&[])).into()),
            SrcOrigin::Generated(_)
        ));
        if let Some(dir) = env::var_os("RUFA_TOOL_OUTPUT") {
            std::fs::write(PathBuf::from(dir).join("local.zst"), bytes).unwrap();
        }
    }
}
