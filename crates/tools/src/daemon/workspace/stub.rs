//! Non-Linux stand-in: the crate builds, every operation is unsupported.

use std::path::Path;

use super::{FsError, Listing, ReadOut, SearchOut, Stop};

/// A slice of raw bytes read.
#[derive(Debug)]
pub struct BytesOut {
    pub size: u64,
    pub data: Vec<u8>,
}

pub struct WorkspaceRoot;
pub struct Workspace;
#[derive(Default)]
pub struct HostRoots;

impl HostRoots {
    pub fn open(
        _specs: &[neo_core::roots::RootSpec],
        _limit: u64,
        _workspaces: Option<&Path>,
    ) -> (HostRoots, Vec<String>) {
        (HostRoots, Vec::new())
    }
    pub fn infos(&self) -> Vec<super::RootInfo> {
        Vec::new()
    }
}

impl WorkspaceRoot {
    pub fn open(_path: &Path, _quota: u64) -> Result<WorkspaceRoot, FsError> {
        Ok(WorkspaceRoot)
    }
    pub fn workspace(&self, session: &str) -> Result<Workspace, FsError> {
        if super::valid_session_id(session) {
            Ok(Workspace)
        } else {
            Err(FsError::InvalidSession)
        }
    }
    pub fn adopt_old_names(&self) -> Result<usize, FsError> {
        Ok(0)
    }
    pub fn with_host_roots(self, _h: HostRoots) -> WorkspaceRoot {
        self
    }
    pub fn host_infos(&self) -> Vec<super::RootInfo> {
        Vec::new()
    }
    pub fn target(
        &self,
        session: &str,
        path: &str,
    ) -> Result<(Workspace, String, Option<String>), FsError> {
        self.workspace(session).map(|w| (w, path.to_string(), None))
    }
    pub fn target_in(
        &self,
        session: &str,
        path: &str,
        _grants: Option<&[neo_core::profile_policy::RootGrant]>,
    ) -> Result<(Workspace, String, Option<String>), FsError> {
        self.target(session, path)
    }
    pub fn check_cwd_grants(
        &self,
        _cwd: Option<&str>,
        _grants: Option<&[neo_core::profile_policy::RootGrant]>,
    ) -> Result<(), FsError> {
        Ok(())
    }
    pub fn cwd_dir(
        &self,
        _session: &str,
        _cwd: Option<&str>,
    ) -> Result<std::os::fd::OwnedFd, FsError> {
        Err(FsError::Unsupported)
    }
    pub fn drop_workspace(&self, _session: &str) -> Result<(), FsError> {
        Err(FsError::Unsupported)
    }
    pub fn purge_orphans(&self) -> Result<usize, FsError> {
        Err(FsError::Unsupported)
    }
    pub fn purge_legacy_sessions(&self, _keep_prefixes: &[&str]) -> Result<usize, FsError> {
        Err(FsError::Unsupported)
    }
}

impl Workspace {
    pub fn read(
        &self,
        _p: &str,
        _offset: u64,
        _limit: usize,
        _budget: usize,
    ) -> Result<ReadOut, FsError> {
        Err(FsError::Unsupported)
    }
    pub fn write_atomic(&self, _p: &str, _data: &[u8], _s: &Stop) -> Result<(), FsError> {
        Err(FsError::Unsupported)
    }
    pub fn patch(&self, _p: &str, _old: &str, _new: &str, _s: &Stop) -> Result<(), FsError> {
        Err(FsError::Unsupported)
    }
    pub fn list(&self, _p: &str, _depth: u32, _max: usize, _s: &Stop) -> Result<Listing, FsError> {
        Err(FsError::Unsupported)
    }
    pub fn search(
        &self,
        _p: &str,
        _pattern: &str,
        _icase: bool,
        _s: &Stop,
    ) -> Result<SearchOut, FsError> {
        Err(FsError::Unsupported)
    }
    pub fn walk_sources(
        &self,
        _p: &str,
        _s: &Stop,
        _visit: &mut crate::intel::Visit<'_>,
    ) -> Result<bool, FsError> {
        Err(FsError::Unsupported)
    }
    pub fn search_with(
        &self,
        _p: &str,
        _spec: &super::SearchSpec,
        _s: &Stop,
    ) -> Result<SearchOut, FsError> {
        Err(FsError::Unsupported)
    }
    pub fn is_read_only(&self) -> bool {
        false
    }
    pub fn stamp(&self, _p: &str) -> Result<Option<super::FileStamp>, FsError> {
        Err(FsError::Unsupported)
    }
    pub fn read_whole(&self, _p: &str, _max: u64) -> Result<(Vec<u8>, super::FileStamp), FsError> {
        Err(FsError::Unsupported)
    }
    pub fn remove_file(&self, _p: &str, _s: &Stop) -> Result<(), FsError> {
        Err(FsError::Unsupported)
    }
    pub fn remove_dir(&self, _p: &str, _s: &Stop) -> Result<(), FsError> {
        Err(FsError::Unsupported)
    }
    pub fn make_dir(&self, _p: &str, _s: &Stop) -> Result<(), FsError> {
        Err(FsError::Unsupported)
    }
    pub fn rename(&self, _a: &str, _b: &str, _s: &Stop) -> Result<(), FsError> {
        Err(FsError::Unsupported)
    }
    pub fn remove_tree(&self, _p: &str, _s: &Stop) -> Result<usize, FsError> {
        Err(FsError::Unsupported)
    }
    pub fn read_bytes(
        &self,
        _p: &str,
        _offset: u64,
        _len: usize,
        _max_size: u64,
    ) -> Result<BytesOut, FsError> {
        Err(FsError::Unsupported)
    }
    pub fn precheck_write(&self, _p: &str) -> Result<(), FsError> {
        Err(FsError::Unsupported)
    }
    pub fn invalidate_usage(&self) {}
}
