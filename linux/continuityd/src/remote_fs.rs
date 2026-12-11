use crate::peer_pool::PeerPool;
use crate::proto;
use fuser::{
    BackgroundSession, FileAttr, FileType, Filesystem, MountOption, ReplyAttr, ReplyCreate,
    ReplyData, ReplyEmpty, ReplyEntry, ReplyOpen, ReplyStatfs, ReplyWrite, ReplyDirectory,
    Request,
};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::runtime::Handle;
use tracing::info;

const TTL: Duration = Duration::from_secs(5);
const MAX_CHUNK: usize = 512 * 1024;

#[derive(Clone)]
enum CachedMeta {
    Entry(proto::FsEntry),
    NotFound,
}

struct MetaCache {
    entries: HashMap<String, (CachedMeta, Instant)>,
    dirs: HashMap<String, (Vec<proto::FsEntry>, Instant)>,
}

impl MetaCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            dirs: HashMap::new(),
        }
    }

    fn get_entry(&mut self, path: &str) -> Option<Result<proto::FsEntry, i32>> {
        let now = Instant::now();
        if let Some((val, ts)) = self.entries.get(path) {
            if now.duration_since(*ts) < TTL {
                return Some(match val {
                    CachedMeta::Entry(e) => Ok(e.clone()),
                    CachedMeta::NotFound => Err(libc::ENOENT),
                });
            }
            self.entries.remove(path);
        }
        // If parent directory listing is fresh and doesn't contain this child, it's ENOENT.
        if !path.is_empty() {
            let pp = parent_path(path);
            if let Some((_, ts)) = self.dirs.get(pp) {
                if now.duration_since(*ts) < TTL {
                    return Some(Err(libc::ENOENT));
                }
            }
        }
        None
    }

    fn put_entry(&mut self, path: &str, entry: proto::FsEntry) {
        self.entries
            .insert(path.to_string(), (CachedMeta::Entry(entry), Instant::now()));
    }

    fn put_not_found(&mut self, path: &str) {
        self.entries
            .insert(path.to_string(), (CachedMeta::NotFound, Instant::now()));
    }

    fn get_dir(&mut self, path: &str) -> Option<Vec<proto::FsEntry>> {
        if let Some((list, ts)) = self.dirs.get(path) {
            if ts.elapsed() < TTL {
                return Some(list.clone());
            }
            self.dirs.remove(path);
        }
        None
    }

    fn put_dir(&mut self, path: &str, list: Vec<proto::FsEntry>) {
        let now = Instant::now();
        for e in &list {
            let cp = child_path(path, &e.name);
            self.entries.insert(cp, (CachedMeta::Entry(e.clone()), now));
        }
        self.dirs.insert(path.to_string(), (list, now));
    }

    fn invalidate(&mut self, path: &str) {
        self.entries.remove(path);
        self.dirs.remove(path);
        if !path.is_empty() {
            let pp = parent_path(path);
            self.dirs.remove(pp);
            self.entries.remove(pp);
        }
    }
}

struct InodeMap {
    next_ino: u64,
    ino_to_path: HashMap<u64, String>,
    path_to_ino: HashMap<String, u64>,
}

impl InodeMap {
    fn new() -> Self {
        let mut ino_to_path = HashMap::new();
        let mut path_to_ino = HashMap::new();
        ino_to_path.insert(1, String::new());
        path_to_ino.insert(String::new(), 1);
        Self {
            next_ino: 2,
            ino_to_path,
            path_to_ino,
        }
    }

    fn path(&self, ino: u64) -> Option<String> {
        self.ino_to_path.get(&ino).cloned()
    }

    fn get_or_insert(&mut self, path: &str) -> u64 {
        if let Some(&ino) = self.path_to_ino.get(path) {
            return ino;
        }
        let ino = self.next_ino;
        self.next_ino += 1;
        self.ino_to_path.insert(ino, path.to_string());
        self.path_to_ino.insert(path.to_string(), ino);
        ino
    }

    fn remove_path(&mut self, path: &str) {
        if let Some(ino) = self.path_to_ino.remove(path) {
            self.ino_to_path.remove(&ino);
        }
    }

    fn rename_prefix(&mut self, old_path: &str, new_path: &str) {
        let old_slash = format!("{old_path}/");
        let updates: Vec<(u64, String, String)> = self
            .path_to_ino
            .iter()
            .filter_map(|(p, &ino)| {
                if p == old_path {
                    Some((ino, p.clone(), new_path.to_string()))
                } else if let Some(rest) = p.strip_prefix(&old_slash) {
                    Some((ino, p.clone(), format!("{new_path}/{rest}")))
                } else {
                    None
                }
            })
            .collect();
        for (ino, old_p, new_p) in updates {
            self.path_to_ino.remove(&old_p);
            self.path_to_ino.insert(new_p.clone(), ino);
            self.ino_to_path.insert(ino, new_p);
        }
    }
}

fn child_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

fn parent_path(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((p, _)) => p,
        None => "",
    }
}

struct AndroidFs {
    pool: Arc<PeerPool>,
    rt: Handle,
    inodes: Mutex<InodeMap>,
    cache: Mutex<MetaCache>,
    uid: u32,
    gid: u32,
}

impl AndroidFs {
    fn new(pool: Arc<PeerPool>, rt: Handle) -> Self {
        Self {
            pool,
            rt,
            inodes: Mutex::new(InodeMap::new()),
            cache: Mutex::new(MetaCache::new()),
            uid: unsafe { libc::getuid() },
            gid: unsafe { libc::getgid() },
        }
    }

    fn rpc(&self, op: proto::fs_request::Op) -> Result<proto::FsResponse, i32> {
        let req = proto::FsRequest { op: Some(op) };
        let resp = self
            .rt
            .block_on(self.pool.fs_request(req))
            .map_err(|_| libc::EIO)?;
        if resp.errno_code != 0 {
            return Err(resp.errno_code);
        }
        Ok(resp)
    }

    fn to_attr(&self, ino: u64, e: &proto::FsEntry) -> FileAttr {
        let kind = if e.is_dir {
            FileType::Directory
        } else {
            FileType::RegularFile
        };
        let perm = if e.mode != 0 {
            (e.mode & 0o777) as u16
        } else if e.is_dir {
            0o755
        } else {
            0o644
        };
        let mtime = UNIX_EPOCH + Duration::from_secs(e.mtime_sec.max(0) as u64);
        let blocks = (e.size + 511) / 512;
        FileAttr {
            ino,
            size: e.size,
            blocks,
            atime: mtime,
            mtime,
            ctime: mtime,
            crtime: mtime,
            kind,
            perm,
            nlink: if e.is_dir { 2 } else { 1 },
            uid: self.uid,
            gid: self.gid,
            rdev: 0,
            blksize: 4096,
            flags: 0,
        }
    }

    fn path_for(&self, ino: u64) -> Result<String, i32> {
        self.inodes
            .lock()
            .unwrap()
            .path(ino)
            .ok_or(libc::ENOENT)
    }

    fn stat_entry(&self, path: &str) -> Result<proto::FsEntry, i32> {
        let cached = self.cache.lock().unwrap().get_entry(path);
        if let Some(res) = cached {
            return res;
        }
        match self.rpc(proto::fs_request::Op::Stat(proto::FsStatReq {
            path: path.to_string(),
        })) {
            Ok(resp) => {
                let entry = resp.entry.ok_or(libc::EIO)?;
                self.cache.lock().unwrap().put_entry(path, entry.clone());
                Ok(entry)
            }
            Err(e) => {
                if e == libc::ENOENT {
                    self.cache.lock().unwrap().put_not_found(path);
                }
                Err(e)
            }
        }
    }

    fn stat_path(&self, path: &str, ino: u64) -> Result<FileAttr, i32> {
        let entry = self.stat_entry(path)?;
        Ok(self.to_attr(ino, &entry))
    }
}

impl Filesystem for AndroidFs {
    fn lookup(&mut self, _req: &Request<'_>, parent: u64, name: &OsStr, reply: ReplyEntry) {
        let Some(name_str) = name.to_str() else {
            reply.error(libc::ENOENT);
            return;
        };
        let Ok(parent_p) = self.path_for(parent) else {
            reply.error(libc::ENOENT);
            return;
        };
        let p = child_path(&parent_p, name_str);
        match self.stat_entry(&p) {
            Ok(entry) => {
                let ino = self.inodes.lock().unwrap().get_or_insert(&p);
                reply.entry(&TTL, &self.to_attr(ino, &entry), 0);
            }
            Err(e) => reply.error(e),
        }
    }

    fn getattr(&mut self, _req: &Request<'_>, ino: u64, reply: ReplyAttr) {
        let Ok(p) = self.path_for(ino) else {
            reply.error(libc::ENOENT);
            return;
        };
        match self.stat_path(&p, ino) {
            Ok(attr) => reply.attr(&TTL, &attr),
            Err(e) => reply.error(e),
        }
    }

    fn setattr(
        &mut self,
        _req: &Request<'_>,
        ino: u64,
        _mode: Option<u32>,
        _uid: Option<u32>,
        _gid: Option<u32>,
        size: Option<u64>,
        _atime: Option<fuser::TimeOrNow>,
        _mtime: Option<fuser::TimeOrNow>,
        _ctime: Option<SystemTime>,
        _fh: Option<u64>,
        _crtime: Option<SystemTime>,
        _chgtime: Option<SystemTime>,
        _bkuptime: Option<SystemTime>,
        _flags: Option<u32>,
        reply: ReplyAttr,
    ) {
        let Ok(p) = self.path_for(ino) else {
            reply.error(libc::ENOENT);
            return;
        };
        if let Some(new_size) = size {
            match self.rpc(proto::fs_request::Op::Truncate(proto::FsTruncateReq {
                path: p.clone(),
                size: new_size,
            })) {
                Ok(resp) => {
                    if let Some(entry) = resp.entry {
                        self.cache.lock().unwrap().put_entry(&p, entry.clone());
                        reply.attr(&TTL, &self.to_attr(ino, &entry));
                    } else {
                        reply.error(libc::EIO);
                    }
                }
                Err(e) => reply.error(e),
            }
        } else {
            match self.stat_path(&p, ino) {
                Ok(attr) => reply.attr(&TTL, &attr),
                Err(e) => reply.error(e),
            }
        }
    }

    fn readdir(
        &mut self,
        _req: &Request<'_>,
        ino: u64,
        _fh: u64,
        offset: i64,
        mut reply: ReplyDirectory,
    ) {
        let Ok(p) = self.path_for(ino) else {
            reply.error(libc::ENOENT);
            return;
        };
        let cached = self.cache.lock().unwrap().get_dir(&p);
        let entries = if let Some(c) = cached {
            c
        } else {
            let resp = match self.rpc(proto::fs_request::Op::ReadDir(proto::FsReadDirReq {
                path: p.clone(),
            })) {
                Ok(r) => r,
                Err(e) => {
                    reply.error(e);
                    return;
                }
            };
            self.cache.lock().unwrap().put_dir(&p, resp.entries.clone());
            resp.entries
        };

        let mut items: Vec<(u64, FileType, String)> = Vec::with_capacity(entries.len() + 2);
        let parent_ino = {
            let mut map = self.inodes.lock().unwrap();
            let pp = parent_path(&p);
            if p.is_empty() {
                1
            } else {
                map.get_or_insert(pp)
            }
        };
        items.push((ino, FileType::Directory, ".".to_string()));
        items.push((parent_ino, FileType::Directory, "..".to_string()));

        {
            let mut map = self.inodes.lock().unwrap();
            for e in entries {
                let cp = child_path(&p, &e.name);
                let c_ino = map.get_or_insert(&cp);
                let kind = if e.is_dir {
                    FileType::Directory
                } else {
                    FileType::RegularFile
                };
                items.push((c_ino, kind, e.name));
            }
        }

        for (i, (c_ino, kind, name)) in items.into_iter().enumerate().skip(offset as usize) {
            if reply.add(c_ino, (i + 1) as i64, kind, name) {
                break;
            }
        }
        reply.ok();
    }

    fn open(&mut self, _req: &Request<'_>, _ino: u64, _flags: i32, reply: ReplyOpen) {
        reply.opened(0, 0);
    }

    fn opendir(&mut self, _req: &Request<'_>, _ino: u64, _flags: i32, reply: ReplyOpen) {
        reply.opened(0, 0);
    }

    fn read(
        &mut self,
        _req: &Request<'_>,
        ino: u64,
        _fh: u64,
        offset: i64,
        size: u32,
        _flags: i32,
        _lock_owner: Option<u64>,
        reply: ReplyData,
    ) {
        let Ok(p) = self.path_for(ino) else {
            reply.error(libc::ENOENT);
            return;
        };
        let mut out = Vec::new();
        let mut cur_off = offset.max(0) as u64;
        let mut remaining = size as usize;
        while remaining > 0 {
            let want = remaining.min(MAX_CHUNK) as u32;
            match self.rpc(proto::fs_request::Op::Read(proto::FsReadReq {
                path: p.clone(),
                offset: cur_off,
                len: want,
            })) {
                Ok(resp) => {
                    let n = resp.data.len();
                    if n == 0 {
                        break;
                    }
                    out.extend_from_slice(&resp.data);
                    cur_off += n as u64;
                    remaining -= n;
                    if (n as u32) < want {
                        break;
                    }
                }
                Err(e) => {
                    reply.error(e);
                    return;
                }
            }
        }
        reply.data(&out);
    }

    fn write(
        &mut self,
        _req: &Request<'_>,
        ino: u64,
        _fh: u64,
        offset: i64,
        data: &[u8],
        _write_flags: u32,
        _flags: i32,
        _lock_owner: Option<u64>,
        reply: ReplyWrite,
    ) {
        let Ok(p) = self.path_for(ino) else {
            reply.error(libc::ENOENT);
            return;
        };
        let mut total = 0usize;
        let mut cur_off = offset.max(0) as u64;
        for chunk in data.chunks(MAX_CHUNK) {
            match self.rpc(proto::fs_request::Op::Write(proto::FsWriteReq {
                path: p.clone(),
                offset: cur_off,
                data: chunk.to_vec(),
                create: false,
                truncate: false,
            })) {
                Ok(resp) => {
                    let w = resp.written as usize;
                    total += w;
                    cur_off += w as u64;
                    if let Some(entry) = resp.entry {
                        self.cache.lock().unwrap().put_entry(&p, entry);
                    }
                }
                Err(e) => {
                    reply.error(e);
                    return;
                }
            }
        }
        reply.written(total as u32);
    }

    fn create(
        &mut self,
        _req: &Request<'_>,
        parent: u64,
        name: &OsStr,
        _mode: u32,
        _umask: u32,
        flags: i32,
        reply: ReplyCreate,
    ) {
        let Some(name_str) = name.to_str() else {
            reply.error(libc::EINVAL);
            return;
        };
        let Ok(parent_p) = self.path_for(parent) else {
            reply.error(libc::ENOENT);
            return;
        };
        let p = child_path(&parent_p, name_str);
        match self.rpc(proto::fs_request::Op::Write(proto::FsWriteReq {
            path: p.clone(),
            offset: 0,
            data: Vec::new(),
            create: true,
            truncate: (flags & libc::O_TRUNC) != 0,
        })) {
            Ok(resp) => {
                if let Some(entry) = resp.entry {
                    self.cache.lock().unwrap().invalidate(&p);
                    self.cache.lock().unwrap().put_entry(&p, entry.clone());
                    let ino = self.inodes.lock().unwrap().get_or_insert(&p);
                    reply.created(&TTL, &self.to_attr(ino, &entry), 0, 0, 0);
                } else {
                    reply.error(libc::EIO);
                }
            }
            Err(e) => reply.error(e),
        }
    }

    fn mkdir(
        &mut self,
        _req: &Request<'_>,
        parent: u64,
        name: &OsStr,
        _mode: u32,
        _umask: u32,
        reply: ReplyEntry,
    ) {
        let Some(name_str) = name.to_str() else {
            reply.error(libc::EINVAL);
            return;
        };
        let Ok(parent_p) = self.path_for(parent) else {
            reply.error(libc::ENOENT);
            return;
        };
        let p = child_path(&parent_p, name_str);
        match self.rpc(proto::fs_request::Op::Mkdir(proto::FsMkdirReq {
            path: p.clone(),
        })) {
            Ok(resp) => {
                if let Some(entry) = resp.entry {
                    self.cache.lock().unwrap().invalidate(&p);
                    self.cache.lock().unwrap().put_entry(&p, entry.clone());
                    let ino = self.inodes.lock().unwrap().get_or_insert(&p);
                    reply.entry(&TTL, &self.to_attr(ino, &entry), 0);
                } else {
                    reply.error(libc::EIO);
                }
            }
            Err(e) => reply.error(e),
        }
    }

    fn unlink(&mut self, _req: &Request<'_>, parent: u64, name: &OsStr, reply: ReplyEmpty) {
        let Some(name_str) = name.to_str() else {
            reply.error(libc::EINVAL);
            return;
        };
        let Ok(parent_p) = self.path_for(parent) else {
            reply.error(libc::ENOENT);
            return;
        };
        let p = child_path(&parent_p, name_str);
        match self.rpc(proto::fs_request::Op::Unlink(proto::FsUnlinkReq {
            path: p.clone(),
        })) {
            Ok(_) => {
                self.inodes.lock().unwrap().remove_path(&p);
                self.cache.lock().unwrap().invalidate(&p);
                reply.ok();
            }
            Err(e) => reply.error(e),
        }
    }

    fn rmdir(&mut self, req: &Request<'_>, parent: u64, name: &OsStr, reply: ReplyEmpty) {
        self.unlink(req, parent, name, reply);
    }

    fn rename(
        &mut self,
        _req: &Request<'_>,
        parent: u64,
        name: &OsStr,
        newparent: u64,
        newname: &OsStr,
        _flags: u32,
        reply: ReplyEmpty,
    ) {
        let (Some(old_n), Some(new_n)) = (name.to_str(), newname.to_str()) else {
            reply.error(libc::EINVAL);
            return;
        };
        let (Ok(old_parent), Ok(new_parent)) = (self.path_for(parent), self.path_for(newparent))
        else {
            reply.error(libc::ENOENT);
            return;
        };
        let old_p = child_path(&old_parent, old_n);
        let new_p = child_path(&new_parent, new_n);
        match self.rpc(proto::fs_request::Op::Rename(proto::FsRenameReq {
            from_path: old_p.clone(),
            to_path: new_p.clone(),
        })) {
            Ok(_) => {
                self.inodes.lock().unwrap().rename_prefix(&old_p, &new_p);
                {
                    let mut c = self.cache.lock().unwrap();
                    c.invalidate(&old_p);
                    c.invalidate(&new_p);
                }
                reply.ok();
            }
            Err(e) => reply.error(e),
        }
    }

    fn flush(&mut self, _req: &Request<'_>, _ino: u64, _fh: u64, _lock_owner: u64, reply: ReplyEmpty) {
        reply.ok();
    }

    fn release(
        &mut self,
        _req: &Request<'_>,
        _ino: u64,
        _fh: u64,
        _flags: i32,
        _lock_owner: Option<u64>,
        _flush: bool,
        reply: ReplyEmpty,
    ) {
        reply.ok();
    }

    fn releasedir(&mut self, _req: &Request<'_>, _ino: u64, _fh: u64, _flags: i32, reply: ReplyEmpty) {
        reply.ok();
    }

    fn statfs(&mut self, _req: &Request<'_>, _ino: u64, reply: ReplyStatfs) {
        reply.statfs(10_000_000, 5_000_000, 5_000_000, 1_000_000, 500_000, 4096, 255, 4096);
    }
}

pub struct RemoteFsMount {
    mount_point: PathBuf,
    symlink_path: Option<PathBuf>,
    _session: BackgroundSession,
}

impl RemoteFsMount {
    pub fn mount(pool: Arc<PeerPool>, rt: Handle) -> anyhow::Result<Self> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })));
        let mount_point = runtime.join("continuity").join("phone");
        let _ = std::process::Command::new("fusermount3")
            .args(["-u", "-z"])
            .arg(&mount_point)
            .status();
        std::fs::create_dir_all(&mount_point)?;

        let fs = AndroidFs::new(pool, rt);
        let opts = [MountOption::FSName("continuity".to_string()), MountOption::RW];
        let session = fuser::spawn_mount2(fs, &mount_point, &opts)?;

        let symlink_path = dirs::home_dir().map(|h| h.join("Phone"));
        if let Some(ref link) = symlink_path {
            let _ = std::process::Command::new("fusermount3")
                .args(["-u", "-z"])
                .arg(link)
                .status();
            if let Ok(meta) = std::fs::symlink_metadata(link) {
                if meta.file_type().is_symlink() {
                    let _ = std::fs::remove_file(link);
                } else if meta.is_dir() {
                    let _ = std::fs::remove_dir(link);
                }
            }
            if !link.exists() {
                let _ = std::os::unix::fs::symlink(&mount_point, link);
            }
        }

        info!(
            "Mounted Android storage at {} (symlink ~/Phone)",
            mount_point.display()
        );
        Ok(Self {
            mount_point,
            symlink_path,
            _session: session,
        })
    }
}

impl Drop for RemoteFsMount {
    fn drop(&mut self) {
        if let Some(ref link) = self.symlink_path {
            if let Ok(meta) = std::fs::symlink_metadata(link) {
                if meta.file_type().is_symlink() {
                    let _ = std::fs::remove_file(link);
                }
            }
        }
        info!("Unmounting Android storage at {}", self.mount_point.display());
    }
}
