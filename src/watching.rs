use super::{Active, Path, PathBuf, egui, storage};
use notify::{
    Event, EventKind, RecursiveMode, Watcher,
    event::{ModifyKind, RenameMode},
};
use std::{
    collections::BTreeSet,
    sync::{atomic::Ordering, mpsc},
    time::{Duration, Instant},
};

pub(super) const WATCH_CHECK: Duration = Duration::from_secs(60);
const RETRY_WATCH: Duration = Duration::from_secs(5);
const COALESCE: Duration = Duration::from_millis(45);
const EVENT_LIMIT: usize = 1024;

impl Active {
    pub(super) fn start_watcher(&mut self, ctx: &egui::Context) {
        let (sender, receiver) = mpsc::sync_channel(EVENT_LIMIT);
        let repaint = ctx.clone();
        let overflow = self.watch_overflow.clone();
        let root = self.project.root.clone();
        let excluded = self.excluded.clone();
        let watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            if event.as_ref().is_ok_and(|event| {
                matches!(event.kind, EventKind::Access(_))
                    || (!event.need_rescan()
                        && !event.paths.is_empty()
                        && event.paths.iter().all(|path| {
                            path.strip_prefix(&root).is_ok_and(|path| {
                                excluded.iter().any(|p| path.starts_with(p))
                                    || path.file_name().is_some_and(|name| {
                                        name.to_string_lossy()
                                            .starts_with(storage::METADATA_TEMP_PREFIX)
                                    })
                                    || (!matches!(
                                        event.kind,
                                        EventKind::Modify(ModifyKind::Name(_))
                                    ) && storage::ignored(path, &[]))
                            })
                        }))
            }) {
                return;
            }
            if let Err(mpsc::TrySendError::Full(_)) = sender.try_send(event) {
                overflow.store(true, Ordering::Release);
            }
            repaint.request_repaint();
        });
        if let Ok(mut watcher) = watcher
            && watcher
                .watch(&self.project.root, RecursiveMode::Recursive)
                .is_ok()
        {
            self.watcher = Some(watcher);
            self.events = Some(receiver);
        } else {
            self.watcher = None;
            self.events = None;
        }
        let delay = if self.watcher.is_some() {
            WATCH_CHECK
        } else {
            RETRY_WATCH
        };
        self.watch_check_at = Instant::now() + delay;
        ctx.request_repaint_after(delay);
    }

    pub(super) fn ignores(&self, relative: &Path) -> bool {
        storage::ignored(relative, &self.excluded) || self.layout.is_hidden(relative)
    }

    pub(super) fn start_scan(&mut self, ctx: &egui::Context) {
        if self.pending_scan.is_some() {
            self.scan_again = true;
        } else {
            self.scan_paths(vec![PathBuf::new()], ctx);
        }
    }

    pub(super) fn restart_scan(&mut self, ctx: &egui::Context) {
        // Discard the running result, then let the same scan slot start the replacement.
        self.scan_again = true;
        if self.pending_scan.is_none() {
            self.scan_again = false;
            self.start_scan(ctx);
        }
    }

    fn scan_paths(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        let (sender, receiver) = mpsc::channel();
        let root = self.project.root.clone();
        let excluded = self.excluded.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let snapshots = paths
                .iter()
                .map(|path| storage::scan_scope(&root, path, &excluded))
                .collect();
            let _ = sender.send(snapshots);
            repaint.request_repaint();
        });
        self.pending_scan = Some(receiver);
    }

    fn queue_watch_path(&mut self, full: &Path, folder_metadata: bool) {
        let Ok(relative) = full.strip_prefix(&self.project.root) else {
            return;
        };
        if relative.as_os_str().is_empty()
            || storage::ignored(relative, &self.excluded)
            || (self.layout.is_hidden(relative)
                && !self.layout.visibility.has_restored_files_in(relative))
            || (folder_metadata && self.folders.contains(relative))
        {
            return;
        }
        self.invalidate_preview(full.to_owned());
        self.pending_paths.insert(relative.to_owned());
        self.rescan_at
            .get_or_insert_with(|| Instant::now() + COALESCE);
    }

    fn invalidate_preview(&mut self, path: PathBuf) {
        if self.reset_previews {
            return;
        }
        self.changed_previews.insert(path);
        if self.changed_previews.len() > EVENT_LIMIT {
            self.changed_previews.clear();
            self.reset_previews = true;
        }
    }

    fn watch_event(&mut self, event: Event, ctx: &egui::Context) {
        let expired = |at: Instant| at.elapsed() > Duration::from_millis(250);
        if self
            .pending_rename
            .as_ref()
            .is_some_and(|(_, _, at)| expired(*at))
        {
            self.pending_rename = None;
        }
        let kind = event.kind;
        let tracker = event.tracker();
        match (kind, event.paths.as_slice()) {
            (EventKind::Modify(ModifyKind::Name(RenameMode::Both)), [old, new]) => {
                self.pending_rename = None;
                if self.apply_rename(old, new) {
                    self.mark_edited(ctx);
                }
            }
            (EventKind::Modify(ModifyKind::Name(RenameMode::From)), [old]) => {
                self.pending_rename = Some((old.clone(), tracker, Instant::now()));
            }
            (EventKind::Modify(ModifyKind::Name(RenameMode::To)), [new]) => {
                if let Some((old, previous_tracker, _)) = self.pending_rename.take()
                    && previous_tracker == tracker
                    && self.apply_rename(&old, new)
                {
                    self.mark_edited(ctx);
                }
            }
            _ => self.pending_rename = None,
        }
        let folder_metadata =
            matches!(kind, EventKind::Modify(m) if !matches!(m, ModifyKind::Name(_)));
        for path in event.paths {
            if folder_metadata
                && let Ok(relative) = path.strip_prefix(&self.project.root)
                && !self.ignores(relative)
                && self
                    .by_path
                    .get(relative)
                    .is_some_and(|&i| self.layout.cards[i].present)
            {
                self.activity = true;
            }
            self.queue_watch_path(&path, folder_metadata);
        }
    }

    pub(super) fn update_files(&mut self, ctx: &egui::Context) -> Option<String> {
        let now = Instant::now();
        let mut recover = self.watch_overflow.swap(false, Ordering::AcqRel);
        let mut reconnect = false;
        for _ in 0..EVENT_LIMIT {
            let Some(result) = self.events.as_ref().map(|events| events.try_recv()) else {
                break;
            };
            match result {
                Ok(Ok(event)) if !event.need_rescan() && !event.paths.is_empty() => {
                    self.watch_event(event, ctx)
                }
                Ok(Ok(_)) => recover = true,
                Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                    recover = true;
                    reconnect = true;
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if recover || self.pending_paths.len() > EVENT_LIMIT {
            self.pending_paths.clear();
            self.pending_rename = None;
            self.rescan_at = None;
            self.reset_previews = true;
            self.restart_scan(ctx);
        }
        if reconnect {
            self.watcher = None;
            self.events = None;
            self.watch_check_at = now;
        }
        if now >= self.watch_check_at {
            // A periodic re-registration covers Windows backend losses that emit no event.
            self.start_watcher(ctx);
            self.start_scan(ctx);
        }
        ctx.request_repaint_after(self.watch_check_at.saturating_duration_since(now));

        let mut errors = 0;
        if let Some(result) = self.pending_scan.as_ref().map(|scan| scan.try_recv())
            && !matches!(result, Err(mpsc::TryRecvError::Empty))
        {
            self.pending_scan = None;
            if std::mem::take(&mut self.scan_again) {
                self.start_scan(ctx);
            } else if let Ok(snapshots) = result {
                for snapshot in snapshots {
                    let full = snapshot.scope.as_os_str().is_empty();
                    let disconnected = full && snapshot.missing;
                    if disconnected {
                        self.watcher = None;
                        self.events = None;
                        self.scanned = false;
                        self.watch_check_at = now + RETRY_WATCH;
                        ctx.request_repaint_after(RETRY_WATCH);
                    }
                    errors += snapshot.unreadable.len();
                    self.apply_snapshot(snapshot, ctx);
                    if !self.scanned && full && !disconnected
                        && !self.separate_canvas_items(&[], false, true).is_empty()
                    {
                        self.mark_dirty(ctx);
                    }
                    self.scanned |= full && !disconnected;
                }
            }
        }
        if self.pending_scan.is_none()
            && let Some(at) = self.rescan_at
        {
            if now >= at {
                self.rescan_at = None;
                let paths = std::mem::take(&mut self.pending_paths);
                // A directory snapshot also covers the separate events for its children.
                let paths = paths
                    .iter()
                    .filter(|path| {
                        !path
                            .ancestors()
                            .skip(1)
                            .any(|parent| paths.contains(parent))
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                if !paths.is_empty() {
                    self.scan_paths(paths, ctx);
                }
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
        (errors > 0).then(|| {
            format!("{errors} locations could not be read. Try Refresh after checking access.")
        })
    }

    fn apply_snapshot(&mut self, snapshot: storage::Snapshot, ctx: &egui::Context) {
        let mut activity = false;
        let mut saved_layout_changed = false;
        let mut added = Vec::new();
        let scope = &snapshot.scope;
        let mut changed_previews = Vec::new();
        let baseline_ready = self.scanned;
        let mut reset_previews = false;
        let mut invalidate = |path: &Path| {
            if baseline_ready && !reset_previews {
                changed_previews.push(path.to_owned());
                if changed_previews.len() > EVENT_LIMIT {
                    changed_previews.clear();
                    reset_previews = true;
                }
            }
        };
        let covered = |path: &Path, pending: &BTreeSet<PathBuf>| {
            !path.ancestors().any(|parent| pending.contains(parent))
                && (snapshot.missing
                    || !snapshot
                        .unreadable
                        .iter()
                        .any(|parent| path.starts_with(parent)))
        };
        let in_files = |path: &Path| {
            snapshot
                .files
                .binary_search_by(|(file, _)| file.as_path().cmp(path))
                .is_ok()
        };
        let mut mark_missing = |card: &mut storage::Card| {
            if card.present && !in_files(&card.path) && covered(&card.path, &self.pending_paths) {
                card.present = false;
                card.stamp = None;
                invalidate(&card.path);
                activity = true;
            }
        };
        for (_, &index) in self
            .by_path
            .range(scope.clone()..)
            .take_while(|(path, _)| path.starts_with(scope))
        {
            mark_missing(&mut self.layout.cards[index]);
        }
        let removed: Vec<_> = self
            .folders
            .range(scope.clone()..)
            .take_while(|path| path.starts_with(scope))
            .filter(|path| {
                covered(path, &self.pending_paths) && snapshot.folders.binary_search(path).is_err()
            })
            .cloned()
            .collect();
        activity |= !removed.is_empty();
        for path in removed {
            self.folders.remove(&path);
        }
        for folder in snapshot.folders {
            if !self.ignores(&folder) && covered(&folder, &self.pending_paths) {
                activity |= self.folders.insert(folder);
            }
        }
        for (path, stamp) in snapshot.files {
            saved_layout_changed |= self.reconcile_hidden(&path);
            if self.ignores(&path) || !covered(&path, &self.pending_paths) {
                continue;
            }
            if let Some(&index) = self.by_path.get(&path) {
                let card = &mut self.layout.cards[index];
                if !card.present || (stamp.is_some() && card.stamp.is_some() && card.stamp != stamp)
                {
                    activity = true;
                    invalidate(&path);
                }
                card.present = true;
                card.stamp = stamp.or(card.stamp);
            } else {
                self.add_file(path, None);
                if let Some(card) = self.layout.cards.last_mut() {
                    card.stamp = stamp;
                    added.push(card.id);
                }
                activity = true;
                saved_layout_changed = true;
            }
        }
        if self.scanned && !added.is_empty() {
            self.separate_canvas_items(&added, false, false);
        }
        if reset_previews {
            self.reset_previews = true;
            self.changed_previews.clear();
        } else {
            for path in changed_previews {
                self.invalidate_preview(self.project.root.join(path));
            }
        }
        if saved_layout_changed {
            self.mark_dirty(ctx);
        }
        self.activity |= self.scanned && activity;
    }
}
