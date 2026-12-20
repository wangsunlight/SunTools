use std::path::PathBuf;

type Digests = Vec<(&'static str, String)>;

#[derive(Default, Clone)]
pub(super) struct HashState {
    generation: u64,
    path: Option<PathBuf>,
    pub(super) pending: bool,
    pub(super) digests: Digests,
}

impl HashState {
    pub(super) fn begin(&mut self, path: PathBuf) -> u64 {
        self.generation += 1;
        self.path = Some(path);
        self.pending = true;
        self.digests.clear();
        self.generation
    }

    pub(super) fn reset(&mut self) {
        self.generation += 1;
        self.path = None;
        self.pending = false;
        self.digests.clear();
    }

    pub(super) fn path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    pub(super) fn finish(
        &mut self,
        id: u64,
        result: anyhow::Result<Digests>,
    ) -> Option<anyhow::Result<()>> {
        if !self.pending || self.generation != id {
            return None;
        }
        self.pending = false;
        Some(result.map(|rows| self.digests = rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn digests() -> Digests {
        vec![("test", "a".into())]
    }
    #[test]
    fn failure_cannot_keep_previous_digest() {
        let mut s = HashState::default();
        let a = s.begin("A".into());
        s.finish(a, Ok(digests())).unwrap().unwrap();
        let b = s.begin("B".into());
        assert!(s.digests.is_empty());
        assert!(
            s.finish(b, Err(anyhow::anyhow!("read failed")))
                .unwrap()
                .is_err()
        );
        assert!(s.digests.is_empty() && !s.pending);
    }
    #[test]
    fn late_file_and_text_switch() {
        let mut s = HashState::default();
        let a = s.begin("A/foo".into());
        let b = s.begin("B/foo".into());
        s.finish(b, Ok(vec![])).unwrap().unwrap();
        assert!(s.finish(a, Ok(digests())).is_none() && s.digests.is_empty());
        let c = s.begin("C".into());
        s.reset();
        assert!(s.finish(c, Ok(digests())).is_none() && s.path().is_none());
    }
}
