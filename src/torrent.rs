//! 磁力链接（BT）播放引擎：用纯 Rust 的 librqbit 解析种子、只下视频文件，
//! 并通过本地 127.0.0.1 HTTP 服务（支持 Range）交给 mpv 边下边播。
//!
//! 线程模型：一个独立后台线程运行 tokio 运行时，主界面线程只通过 channel 收发消息，
//! 不会阻塞 UI。

use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use librqbit::api::TorrentIdOrHash;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session, SessionOptions,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc as tokio_mpsc;

/// 后台引擎发给界面的状态事件（hash 为 info hash，供侧栏任务列表定位条目）
pub enum TorrentEvent {
    /// 已解析出种子里的视频文件，开始缓冲下载
    Resolved { req: u64, hash: String, title: String, size: u64, cache_dir: String },
    /// 本地流服务就绪，可以交给 mpv 播放
    Ready { req: u64, hash: String, title: String, url: String },
    /// 下载/缓冲进度（约每 0.5 秒一次）；state: 0=校验中 1=下载中 2=暂停 3=错误
    Progress {
        req: u64,
        hash: String,
        loaded: u64,
        total: u64,
        speed_bps: u64,
        paused: bool,
        state: u8,
    },
    /// 选中视频已 100% 下载完成（网络下载/上传已自动暂停，等待归档到 downloads/）
    Finished { req: u64, hash: String, file_path: PathBuf },
    /// 失败（链接无效 / 解析超时 / 没有视频文件等）
    Failed { req: u64, hash: String, message: String },
}

/// 把 BEP9 base32 编码的 32 位 btih 解码成 40 位小写十六进制 info hash
fn base32_btih_to_hex(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    if bytes.len() != 32 {
        return None;
    }
    let mut acc: u64 = 0;
    let mut bits = 0u32;
    let mut out = [0u8; 20];
    let mut oi = 0;
    for &c in bytes {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a',
            b'2'..=b'7' => c - b'2' + 26,
            _ => return None,
        };
        acc = (acc << 5) | (v as u64);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out[oi] = ((acc >> bits) & 0xff) as u8;
            oi += 1;
        }
    }
    if oi != 20 || bits != 0 {
        return None;
    }
    Some(out.iter().map(|b| format!("{b:02x}")).collect())
}

/// 从磁力链接或裸 info hash 中提取 40 位十六进制 hash（小写），兼容 hex 与 base32 btih；提取不到返回空串
pub fn extract_info_hash(magnet: &str) -> String {
    let s = magnet.trim();
    let lower = s.to_ascii_lowercase();
    if let Some(pos) = lower.find("xt=urn:btih:") {
        let rest = &lower[pos + "xt=urn:btih:".len()..];
        let raw: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if raw.len() == 40 && raw.chars().all(|c| c.is_ascii_hexdigit()) {
            return raw;
        }
        if raw.len() == 32 {
            if let Some(h) = base32_btih_to_hex(&raw) {
                return h;
            }
        }
    }
    if s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        return s.to_ascii_lowercase();
    }
    if s.len() == 32 {
        if let Some(h) = base32_btih_to_hex(&lower) {
            return h;
        }
    }
    String::new()
}

enum WorkerMsg {
    Play { req: u64, magnet: String },
    PauseDownload,
    ResumeDownload,
    Stop,
}

/// 正在下载/播放的磁力任务
struct Active {
    req: u64,
    hash: String,
    handle: Arc<ManagedTorrent>,
    file_idx: usize,
    file_len: u64,
    server_task: tokio::task::JoinHandle<()>,
    /// 选中视频文件的完整预期路径（用于完成后通知本地文件位置）
    file_path: PathBuf,
    /// 选中视频的文件名（兜底查找用）
    file_name: String,
    /// 是否已发送过 Finished 事件（只发一次）
    finished: bool,
}

/// 主线程持有的引擎句柄
pub struct TorrentEngine {
    tx: tokio_mpsc::UnboundedSender<WorkerMsg>,
    rx: Receiver<TorrentEvent>,
}

impl TorrentEngine {
    pub fn new() -> Self {
        let (cmd_tx, cmd_rx) = tokio_mpsc::unbounded_channel::<WorkerMsg>();
        let (evt_tx, evt_rx) = channel::<TorrentEvent>();
        let spawn = std::thread::Builder::new()
            .name("haiwan-torrent".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = evt_tx.send(TorrentEvent::Failed {
                            req: 0,
                            hash: String::new(),
                            message: format!("BT 引擎初始化失败：{e}"),
                        });
                        return;
                    }
                };
                rt.block_on(worker_main(cmd_rx, evt_tx));
            });
        if let Err(e) = spawn {
            let _ = cmd_tx.send(WorkerMsg::Stop);
            eprintln!("启动 BT 线程失败：{e}");
        }
        Self {
            tx: cmd_tx,
            rx: evt_rx,
        }
    }

    /// 请求解析并播放一个磁力链接；`req` 由调用方递增，用于区分新旧任务
    pub fn play(&self, req: u64, magnet: &str) {
        let _ = self.tx.send(WorkerMsg::Play {
            req,
            magnet: magnet.to_string(),
        });
    }

    /// 停止当前磁力任务（保留已下载的缓存文件；新任务替换旧任务或手动停止时调用）
    pub fn stop(&self) {
        let _ = self.tx.send(WorkerMsg::Stop);
    }

    /// 暂停磁力网络下载（本地已缓存部分仍可播放）
    pub fn pause_download(&self) {
        let _ = self.tx.send(WorkerMsg::PauseDownload);
    }

    /// 继续磁力网络下载
    pub fn resume_download(&self) {
        let _ = self.tx.send(WorkerMsg::ResumeDownload);
    }

    /// 非阻塞取一条事件
    pub fn try_recv(&self) -> Option<TorrentEvent> {
        self.rx.try_recv().ok()
    }
}

/// 公共 tracker 兜底：磁力链接里没带 tr= 时，不再只靠 DHT 解析/找节点，和 DHT 并行查询
const DEFAULT_TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.demonii.com:1337/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.qu.ax:6969/announce",
    "udp://tracker.dler.org:6969/announce",
    "udp://tracker-udp.gbitt.info:80/announce",
    "udp://tracker2.dler.org:80/announce",
    "udp://tracker.bittor.pw:1337/announce",
    "http://tracker.opentrackr.org:1337/announce",
    "http://tracker.qu.ax:6969/announce",
    "http://tracker.dler.org:6969/announce",
];

// 磁力缓存固定放在便携根目录下的 cache/ 子目录（由 store::cache_dir 统一解析），
// 不再回退到 LOCALAPPDATA、其他盘符或系统临时目录，保证文件都在程序自己的目录里。

async fn worker_main(
    mut cmd_rx: tokio_mpsc::UnboundedReceiver<WorkerMsg>,
    evt_tx: Sender<TorrentEvent>,
) {
    let dir = crate::store::cache_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
            let _ = evt_tx.send(TorrentEvent::Failed {
                req: 0,
                hash: String::new(),
                message: format!("无法创建磁力缓存目录 {}：{e}", dir.display()),
            });
        return;
    }
    let mut opts = SessionOptions::default();
    opts.persistence = None;
    opts.fastresume = false;
    // 会话级默认 tracker：每个任务（含无 tr= 的磁力）都会并行向这些 tracker 查询节点
    opts.trackers = DEFAULT_TRACKERS
        .iter()
        .filter_map(|s| url::Url::parse(s).ok())
        .collect();
    // 开启 UPnP 端口映射：让外部节点能主动连入，冷门种/做种少的种子更容易找到更多 peer
    opts.enable_upnp_port_forwarding = true;

    let session = match Session::new_with_opts(dir.clone(), opts).await {
        Ok(s) => s,
        Err(e) => {
            let _ = evt_tx.send(TorrentEvent::Failed {
                req: 0,
                hash: String::new(),
                message: format!("BT 会话创建失败：{e}"),
            });
            return;
        }
    };

    let active: Arc<Mutex<Option<Active>>> = Arc::new(Mutex::new(None));
    // 当前有效的请求编号（0 表示已停止）；用于取消/丢弃过期的异步任务
    let current_req = Arc::new(AtomicU64::new(0));
    let mut pending: Option<tokio::task::JoinHandle<()>> = None;

    let mut tick = tokio::time::interval(Duration::from_millis(500));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            msg = cmd_rx.recv() => {
                match msg {
                    None => break,
                    Some(WorkerMsg::Stop) => {
                        current_req.store(0, Ordering::SeqCst);
                        if let Some(t) = pending.take() {
                            t.abort();
                        }
                        stop_active(&active, &session).await;
                    }
                    Some(WorkerMsg::Play { req, magnet }) => {
                        current_req.store(req, Ordering::SeqCst);
                        if let Some(t) = pending.take() {
                            t.abort();
                        }
                        stop_active(&active, &session).await;
                        let session2 = session.clone();
                        let active2 = active.clone();
                        let cur2 = current_req.clone();
                        let evt2 = evt_tx.clone();
                        pending = Some(tokio::spawn(async move {
                            resolve_and_start(
                                session2, active2, cur2, evt2, req, magnet,
                            )
                            .await;
                        }));
                    }
                    Some(WorkerMsg::PauseDownload) => {
                        let handle = active.lock().unwrap().as_ref().map(|a| a.handle.clone());
                        if let Some(h) = handle {
                            if !h.is_paused() {
                                let _ = session.pause(&h).await;
                            }
                        }
                    }
                    Some(WorkerMsg::ResumeDownload) => {
                        let handle = active.lock().unwrap().as_ref().map(|a| a.handle.clone());
                        if let Some(h) = handle {
                            if h.is_paused() {
                                let _ = session.unpause(&h).await;
                            }
                        }
                    }
                }
            }
            _ = tick.tick() => {
                let mut failed: Option<(u64, String, String)> = None;
                let mut finished_ev: Option<(u64, String, PathBuf)> = None;
                {
                    let mut guard = active.lock().unwrap();
                    if let Some(a) = guard.as_mut() {
                        let stats = a.handle.stats();
                        if let Some(err) = stats.error.as_deref() {
                            // 任务进入错误态（磁盘满、写入失败等）：立即上报，否则界面会一直停在“缓冲 0%”
                            let one = err
                                .lines()
                                .map(|l| l.trim())
                                .filter(|l| !l.is_empty())
                                .collect::<Vec<_>>()
                                .join(" ");
                            failed = Some((a.req, a.hash.clone(), one));
                        } else {
                            let loaded = stats
                                .file_progress
                                .get(a.file_idx)
                                .copied()
                                .unwrap_or(stats.progress_bytes);
                            let speed = stats
                                .live
                                .as_ref()
                                .map(|l| (l.download_speed.mbps.max(0.0) * 1024.0 * 1024.0) as u64)
                                .unwrap_or(0);
                            let paused = a.handle.is_paused();
                            let done = a.file_len > 0 && loaded >= a.file_len || stats.finished;
                            if done && !a.finished {
                                a.finished = true;
                                finished_ev = Some((
                                    a.req,
                                    a.hash.clone(),
                                    locate_downloaded_file(&dir, &a.file_path, &a.file_name),
                                ));
                            }
                            // 0=校验中(Initializing) 1=下载中(Live) 2=暂停(Paused) 3=错误
                            let state = match stats.state {
                                librqbit::TorrentStatsState::Initializing => 0,
                                librqbit::TorrentStatsState::Live => 1,
                                librqbit::TorrentStatsState::Paused => 2,
                                librqbit::TorrentStatsState::Error => 3,
                            };
                            let _ = evt_tx.send(TorrentEvent::Progress {
                                req: a.req,
                                hash: a.hash.clone(),
                                loaded,
                                total: a.file_len,
                                speed_bps: speed,
                                paused,
                                state,
                            });
                        }
                    }
                }
                if let Some((req, hash, msg)) = failed {
                    stop_active(&active, &session).await;
                    let _ = evt_tx.send(TorrentEvent::Failed {
                        req,
                        hash,
                        message: format!("下载失败：{msg}"),
                    });
                }
                if let Some((req, hash, path)) = finished_ev {
                    // 下载完成后立即暂停 BT 任务，停止继续做种上传占带宽；
                    // 随后由界面停流并归档视频到 downloads/。
                    let handle = active.lock().unwrap().as_ref().map(|a| a.handle.clone());
                    if let Some(h) = handle {
                        if !h.is_paused() {
                            let _ = session.pause(&h).await;
                        }
                    }
                    let _ = evt_tx.send(TorrentEvent::Finished { req, hash, file_path: path });
                }
            }
        }
    }

    current_req.store(0, Ordering::SeqCst);
    if let Some(t) = pending.take() {
        t.abort();
    }
    stop_active(&active, &session).await;
}

/// 停止磁力任务并关闭本地流服务：只从 BT 会话移除任务句柄，绝不删除磁盘上的缓存文件，
/// 以便已下载/未下完的视频保留在 cache/ 中复用与断点续下（清理由用户在菜单里手动触发）。
async fn stop_active(active: &Arc<Mutex<Option<Active>>>, session: &Arc<Session>) {
    let taken = active.lock().unwrap().take();
    if let Some(a) = taken {
        a.server_task.abort();
        let hash = a.handle.info_hash();
        // 先放掉任务句柄，再从会话移除（delete_files=false 保留磁盘文件）
        drop(a);
        let _ = session.delete(TorrentIdOrHash::Hash(hash), false).await;
    }
}

/// 定位下载完成的视频实际路径：优先按预期路径，找不到时在缓存根目录内按文件名兜底查找
fn locate_downloaded_file(root: &Path, expected: &Path, name: &str) -> PathBuf {
    if expected.is_file() {
        return expected.to_path_buf();
    }
    fn walk(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
        if depth > 4 {
            return None;
        }
        let entries = std::fs::read_dir(dir).ok()?;
        for e in entries.flatten() {
            let p = e.path();
            if p.is_file() && p.file_name().map(|s| s.to_string_lossy() == name).unwrap_or(false) {
                return Some(p);
            }
        }
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() {
                if let Some(found) = walk(&p, name, depth + 1) {
                    return Some(found);
                }
            }
        }
        None
    }
    walk(root, name, 0).unwrap_or_else(|| expected.to_path_buf())
}

pub fn is_video_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    matches!(
        ext,
        "mp4" | "mkv" | "avi" | "mov" | "flv" | "wmv" | "webm" | "ts" | "m4v" | "mpg" | "mpeg"
            | "rmvb" | "3gp" | "m2ts" | "vob" | "ogv"
    )
}

async fn resolve_and_start(
    session: Arc<Session>,
    active: Arc<Mutex<Option<Active>>>,
    current_req: Arc<AtomicU64>,
    evt: Sender<TorrentEvent>,
    req: u64,
    magnet: String,
) {
    let magnet = magnet.trim().to_string();
    let hash = extract_info_hash(&magnet);
    let fail = |msg: String| {
        let _ = evt.send(TorrentEvent::Failed { req, hash: hash.clone(), message: msg });
    };
    let valid = magnet.starts_with("magnet:")
        || (magnet.len() == 40 && magnet.chars().all(|c| c.is_ascii_hexdigit()));
    if !valid {
        fail("不是有效的磁力链接（应以 magnet:?xt=urn:btih: 开头）".into());
        return;
    }

    // 1) 解析元数据：只列出文件，不下载
    let list_opts = AddTorrentOptions {
        list_only: true,
        ..Default::default()
    };
    let resp = match tokio::time::timeout(
        Duration::from_secs(60),
        session.add_torrent(AddTorrent::from_url(magnet.clone()), Some(list_opts)),
    )
    .await
    {
        Err(_) => {
            fail("解析种子超时（60 秒内没有连上任何节点）".into());
            return;
        }
        Ok(Err(e)) => {
            fail(format!("解析磁力链接失败：{e}"));
            return;
        }
        Ok(Ok(r)) => r,
    };
    let list = match resp {
        AddTorrentResponse::ListOnly(l) => l,
        _ => {
            fail("解析磁力链接失败（意外的返回结果）".into());
            return;
        }
    };
    if current_req.load(Ordering::SeqCst) != req {
        return;
    }
    let out_dir = list.output_folder.clone();
    let cache_dir_name = out_dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // 元数据已经拿到了：直接用它建任务，不再第二次联网解析磁力（更快也更稳）
    let torrent_bytes = list.torrent_bytes.clone();

    // 2) 选视频文件：视频扩展名中体积最大的那个
    let mut best: Option<(usize, String, u64)> = None;
    let details = match list.info.iter_file_details() {
        Ok(it) => it,
        Err(e) => {
            fail(format!("读取种子文件列表失败：{e}"));
            return;
        }
    };
    for (idx, d) in details.enumerate() {
        let name = match d.filename.to_string() {
            Ok(s) => s,
            Err(_) => continue,
        };
        let len = d.len;
        if len == 0 || !is_video_name(&name) {
            continue;
        }
        if best.as_ref().map(|b| len > b.2).unwrap_or(true) {
            best = Some((idx, name, len));
        }
    }
    let Some((file_idx, full_name, file_len)) = best else {
        fail("种子里没有找到视频文件".into());
        return;
    };
    let title = full_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&full_name)
        .to_string();
    let _ = evt.send(TorrentEvent::Resolved {
        req,
        hash: hash.clone(),
        title: title.clone(),
        size: file_len,
        cache_dir: cache_dir_name,
    });

    // 3) 只下载选中的文件。
    // 注意 librqbit 的 overwrite 命名有误导：overwrite=true 打开文件用 create(true)+truncate(false)，
    // 会保留已有数据并哈希校验后续传（实现断点续下）；overwrite=false 反而用 create_new 遇已存在文件直接报错。
    let dl_opts = AddTorrentOptions {
        only_files: Some(vec![file_idx]),
        overwrite: true,
        ..Default::default()
    };
    let handle = match tokio::time::timeout(
        Duration::from_secs(30),
        session.add_torrent(AddTorrent::TorrentFileBytes(torrent_bytes), Some(dl_opts)),
    )
    .await
    {
        Err(_) => {
            fail("启动下载超时".into());
            return;
        }
        Ok(Err(e)) => {
            fail(format!("启动下载失败：{e}"));
            return;
        }
        Ok(Ok(r)) => match r.into_handle() {
            Some(h) => h,
            None => {
                fail("启动下载失败（没有拿到任务句柄）".into());
                return;
            }
        },
    };
    // 等已有数据检查完成（stream() 需要 metadata 已就绪），最多等 30 秒
    match tokio::time::timeout(Duration::from_secs(30), handle.wait_until_initialized()).await {
        Err(_) => {
            let _ = session
                .delete(TorrentIdOrHash::Hash(handle.info_hash()), false)
                .await;
            fail("初始化下载任务超时".into());
            return;
        }
        Ok(Err(e)) => {
            let _ = session
                .delete(TorrentIdOrHash::Hash(handle.info_hash()), false)
                .await;
            fail(format!("初始化下载任务失败：{e}"));
            return;
        }
        Ok(Ok(())) => {}
    }
    if current_req.load(Ordering::SeqCst) != req {
        let _ = session
            .delete(TorrentIdOrHash::Hash(handle.info_hash()), false)
            .await;
        return;
    }

    // 4) 启动本地 HTTP 流服务（只监听 127.0.0.1，随机端口）
    let listener = match TcpListener::bind("127.0.0.1:0").await {
        Ok(l) => l,
        Err(e) => {
            fail(format!("本地流服务启动失败：{e}"));
            return;
        }
    };
    let addr = match listener.local_addr() {
        Ok(a) => a,
        Err(e) => {
            fail(format!("本地流服务启动失败：{e}"));
            return;
        }
    };
    let url = format!("http://{addr}/video");
    let server_handle = handle.clone();
    let server_task = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let h = server_handle.clone();
                    tokio::spawn(async move {
                        let _ = serve_conn(stream, h, file_idx, file_len).await;
                    });
                }
                Err(_) => break,
            }
        }
    });

    let wait_handle = handle.clone();
    let expected_file = out_dir.join(&full_name);
    *active.lock().unwrap() = Some(Active {
        req,
        hash: hash.clone(),
        handle,
        file_idx,
        file_len,
        server_task,
        file_path: expected_file,
        file_name: title.clone(),
        finished: false,
    });

    // 5) 起播缓冲门槛：等前若干 MB（5%，1MB~8MB 之间）到位再交给 mpv，
    //    避免慢种子边下边播开头就卡死；等待期间 worker 的定时 tick 持续上报 Progress
    let start_bytes = (file_len / 20)
        .clamp(1024 * 1024, 8 * 1024 * 1024)
        .min(file_len);
    loop {
        if current_req.load(Ordering::SeqCst) != req {
            return; // 已取消/切换，清理交给 Stop/Play 处理
        }
        let stats = wait_handle.stats();
        if stats.error.is_some() {
            return; // 出错由 tick 统一上报 Failed 并清理
        }
        let loaded = stats
            .file_progress
            .get(file_idx)
            .copied()
            .unwrap_or(stats.progress_bytes);
        if loaded >= start_bytes {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let _ = evt.send(TorrentEvent::Ready { req, hash, title, url });
}

/// 解析 `Range: bytes=a-b` 请求头（闭区间）
fn parse_range(v: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let v = v.strip_prefix("bytes=")?;
    let first = v.split(',').next()?;
    let (a, b) = first.split_once('-')?;
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        if n == 0 {
            return None;
        }
        return Some((total.saturating_sub(n), total - 1));
    }
    let start: u64 = a.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if b.is_empty() {
        total - 1
    } else {
        b.parse::<u64>().ok()?.min(total - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

/// 处理一条 HTTP 请求：只支持 GET/HEAD，按 Range 从 torrent 文件流里读数据写回
async fn serve_conn(
    mut stream: TcpStream,
    handle: Arc<ManagedTorrent>,
    file_idx: usize,
    file_len: u64,
) -> std::io::Result<()> {
    // 读请求头（读到空行为止）
    let mut buf: Vec<u8> = Vec::with_capacity(2048);
    let mut tmp = [0u8; 1024];
    loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 32 * 1024 {
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf).to_string();
    let mut lines = head.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let is_head = method == "HEAD";
    let mut range: Option<(u64, u64)> = None;
    for line in lines {
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("range:") {
            range = parse_range(v.trim(), file_len);
            break;
        }
    }

    let (start, end, partial) = match range {
        Some((s, e)) => (s, e, true),
        None => (0, file_len.saturating_sub(1), false),
    };
    let len = end.saturating_sub(start) + 1;
    let head_resp = if partial {
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{file_len}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
        )
    } else {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
        )
    };
    stream.write_all(head_resp.as_bytes()).await?;
    if is_head {
        let _ = stream.shutdown().await;
        return Ok(());
    }

    let mut fs = match handle.stream(file_idx) {
        Ok(s) => s,
        Err(_) => {
            let _ = stream.shutdown().await;
            return Ok(());
        }
    };
    if start > 0 {
        fs.seek(SeekFrom::Start(start)).await?;
    }
    let mut remaining = len;
    let mut chunk = vec![0u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(chunk.len() as u64) as usize;
        match fs.read(&mut chunk[..want]).await {
            Ok(0) => break,
            Ok(n) => {
                if stream.write_all(&chunk[..n]).await.is_err() {
                    break;
                }
                remaining -= n as u64;
            }
            Err(_) => break,
        }
    }
    let _ = stream.shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{extract_info_hash, is_video_name, locate_downloaded_file, parse_range};

    #[test]
    fn http_range_cases() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(parse_range("bytes=100-", 1000), Some((100, 999)));
        assert_eq!(parse_range("bytes=-200", 1000), Some((800, 999)));
        assert_eq!(parse_range("bytes=990-2000", 1000), Some((990, 999)));
        assert_eq!(parse_range("bytes=-5000", 1000), Some((0, 999)));
        assert_eq!(parse_range("bytes=100-50", 1000), None);
        assert_eq!(parse_range("bytes=1000-", 1000), None);
        assert_eq!(parse_range("bytes=0-10", 0), None);
        assert_eq!(parse_range("bytes=-0", 1000), None);
        assert_eq!(parse_range("items=0-10", 1000), None);
    }

    #[test]
    fn extract_info_hash_supports_magnet_and_bare() {
        let h = "209c8226b299b308beaf2b9cd3fb49212dbd13ec";
        assert_eq!(extract_info_hash(&format!("magnet:?xt=urn:btih:{h}&dn=Tears")), h);
        assert_eq!(extract_info_hash(&h.to_uppercase()), h);
        assert!(extract_info_hash("magnet:?dn=no-hash").is_empty());

        // BEP9 base32 btih 应与对应 hex hash 归一化为同一结果
        let b32 = "ECOIEJVSTGZQRPVPFOONH62JEEW32E7M";
        assert_eq!(extract_info_hash(&format!("magnet:?xt=urn:btih:{b32}&dn=Tears")), h);
        assert_eq!(extract_info_hash(&b32.to_lowercase()), h);
    }

    #[test]
    fn video_ext_detection() {
        assert!(is_video_name("Movie.MKV"));
        assert!(is_video_name("a.b.c.mp4"));
        assert!(!is_video_name("subtitle.srt"));
        assert!(!is_video_name("noext"));
    }

    #[test]
    fn locate_completed_file_prefers_expected_then_searches() {
        let base = std::path::PathBuf::from("target")
            .join("unit-test-tmp")
            .join(format!("locate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("pack")).unwrap();
        std::fs::write(base.join("pack").join("movie.mp4"), b"x").unwrap();

        // 预期路径正确时直接命中
        let exp = base.join("pack").join("movie.mp4");
        assert_eq!(locate_downloaded_file(&base, &exp, "movie.mp4"), exp);

        // 预期目录算偏时按文件名兜底找到
        let wrong = base.join("other").join("movie.mp4");
        assert_eq!(
            locate_downloaded_file(&base, &wrong, "movie.mp4"),
            base.join("pack").join("movie.mp4")
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
