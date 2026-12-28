//! The FriDrive Agent: the one program on a Device that owns all state.
//! Every client talks to it over the local socket (ADR 0002).

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fridrive_protocol::{
    Activity, ActivitySince, Add, AddProtonStore, AddStore, Alert, AlertData, AlertKind, AlertList,
    AnswerQuestion, Answered, Approve, Approved, ConfirmPhrase, Cost, CostOf, DAYS_MOST,
    DeviceEntry, DeviceList, DeviceRemoved, Done, FailingKind, FileEntry, FileList, FileVersions,
    FolderList, GetFile, HELLO_WITHOUT_RANGE, Health, Hello, HelloParams, Init, Join, JoinAsking,
    JoinCode, LetGo, Line, ListFiles, MAX_LINE, Media, Need, Newest, Next, OldChunkWait, PAGE_MOST,
    PROBLEMS_LISTED, PROTOCOL_VERSION, Problem, ProblemKind, ProblemList, ProblemsPage,
    ProtocolRange, Pushed, REMOVAL_START, Reason, Recover, Recovered, Refuse, RemoveDevice,
    RemoveFolder, RemoveStore, RenameDevice, Response, Restore, Review, ReviewPage, RpcError, Rule,
    RuleEffect, RuleSet, SHORT_LISTED, SamePath, SamePathAnswer, SetRule, ShortFile, ShortFiles,
    ShortFilesPage, Skipped, SkippedPage, Space, Status, Step, Stop, StopKind, StoreAdded,
    StoreEntry, StoreList, StoreRemoved, StoreStatus, SyncStatus, TakenStore, Takeover, Unmeetable,
    Unwatched, VersionEntry, VersionsOf, WaitedIn, WaitsFor, Watched, home, method, read_line,
    socket_path,
};
use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

mod about;
mod backoff;
mod catalog_copies;
mod disk;
mod doubtful;
mod durable;
mod events;
mod exchange;
mod folders;
mod forget;
mod get;
mod health;
mod joins;
mod let_go;
mod library;
mod link;
mod mailbox;
mod mover;
mod operations;
mod pages;
mod reached;
mod recover;
mod retire;
mod sign_in;
mod takeover;
mod wake;

use doubtful::{HeardOf, TRIES, Uncounted, lost_stores};
use folders::{Folders, Only, Pick, RestoreError};
use fridrive_catalog::{
    Answer, Catalog, DeviceDetails, DeviceId, DeviceKey, DeviceName, Devices, Fact, FileId,
    FilesById, FilesFrom, Get, HoldersOf, JobKind, JobProgress, Jobs, Joined, KeptInVaults,
    LastCopies, LastHeard, LibraryRule, Origin, OutOfReach, OutOfReachOf, Outlook, OutlookOf,
    Place, Placements, Question, Removed, RetiredStores, ReviewQueue, StoreId, StoreKind,
    StoreRecord, Stores, Summary, Unreachable, Unreached, VersionId, Versions, View, Waiting,
    WithoutCopy,
};
use fridrive_planner::{Snapshot, holders_passed_over, released};
use health::StoresHealth;
use library::{Confirm, Library, phrase_check};
use operations::{Calls, Op};

/// How long Files must have had no Copy left of their newest Version before
/// that is an Alert: a Version and its first Copy can come in two syncs.
/// `FRIDRIVE_NO_COPY_MS` overrides it.
const NO_COPY_AFTER: std::time::Duration = std::time::Duration::from_secs(10 * 60);

struct Agent {
    home: PathBuf,
    /// `None` until this Device has a Library. Held across `init` so two
    /// clients cannot create one at the same time.
    library: Arc<tokio::sync::Mutex<Option<Library>>>,
    /// The request to join another Device's Library, while one is out.
    joining: tokio::sync::Mutex<Option<Joining>>,
    /// Since when, as far as this Agent has seen, the Library's Stores
    /// cannot meet its Rule: one Alert while it lasts (ADR 0022, P5).
    unmeetable_since: std::sync::Mutex<Option<u64>>,
    /// Since when, as far as this Agent has seen, Files have no Copy left of
    /// their newest Version (`Agent::no_copy_for_long`), in milliseconds since
    /// the Unix epoch, and by the clock that no one sets.
    no_copy_since: std::sync::Mutex<Option<(u64, std::time::Instant)>>,
    /// Every client that subscribed hears these (`events`, ADR 0026).
    events: tokio::sync::broadcast::Sender<Pushed>,
    /// The `Pushed::seq` of the last event sent; changed only with
    /// `library` held, so `status` reads it level with its own state.
    events_seq: AtomicU64,
    /// Names this run, for `Status::events_run`.
    events_run: String,
    /// What the events last told (`events::round`).
    publishing: tokio::sync::Mutex<events::State>,
    /// Told when a Library is put in `library`, so `events` follows it.
    library_set: Arc<tokio::sync::Notify>,
    /// The Devices this recovered one waits on to approve its takeover,
    /// waited for or not (`Agent::ask_approval`), with the code asked with.
    asked: Arc<std::sync::Mutex<HashMap<DeviceId, String>>>,
    /// The requests to join this Device made, and how they ended
    /// (`Status::joins_out`).
    joins: Arc<joins::Joins>,
    /// The positions of the Recovery phrase's words the last `init` asked
    /// back (`Init::check`); changed only with `library` held.
    phrase_check: std::sync::Mutex<Vec<u32>>,
}

/// What `Agent::health` finds.
#[derive(Clone, PartialEq)]
struct HealthNow {
    health: Health,
    /// The first of what is wrong, and how much there is in all.
    why_incomplete: Vec<Problem>,
    problems_total: u64,
    stopped: Option<String>,
    why_stopped: Option<Stop>,
}

/// Keeps `1` in the map `0` while held.
struct Asked(Arc<std::sync::Mutex<HashMap<DeviceId, String>>>, DeviceId);

impl Drop for Asked {
    fn drop(&mut self) {
        (self.0.lock().unwrap_or_else(|e| e.into_inner())).remove(&self.1);
    }
}

/// A request to join, or a recovered Device's to be approved, out.
struct Joining {
    /// Its id in `Agent::joins`, which says how it ended.
    id: u64,
    /// Ends once approved and the Library is here, or the Stores taken
    /// over, having said how in `Agent::joins`.
    waiting: tokio::task::JoinHandle<()>,
    /// Committed once the Device asked handed this one what it waited
    /// for: from then on `join_finish` no longer stops.
    gate: Arc<operations::Gate>,
    /// A recovered Device's wait to be approved, which nothing stops.
    takeover: bool,
}

/// A recovered Device's request to be approved, out (`Agent::ask_approval`).
struct AskedApproval {
    /// The code of its takeover, as shown.
    code: String,
    waiting: Joining,
}

impl Agent {
    /// Answers one call; `op` is how a long one stops and tells its
    /// progress (`operations`).
    async fn handle(&self, method: &str, params: Value, op: &Op) -> Result<Value, RpcError> {
        match method {
            method::HELLO => hello(params),
            method::STATUS => self.status().await,
            method::INIT => self.init().await,
            method::CONFIRM_PHRASE => self.confirm_phrase(params).await,
            method::ADD => self.add(params, op).await,
            method::FOLDERS => self.watched_folders().await,
            method::REMOVE_FOLDER => self.remove_folder(params).await,
            method::SKIPPED => self.skipped(params).await,
            method::VERSIONS => self.versions(params).await,
            method::RESTORE => self.restore(params).await,
            method::ADD_STORE => self.add_store(params).await,
            method::ADD_PROTON_STORE => self.add_proton_store(params, op).await,
            method::SET_RULE => self.set_rule(params).await,
            method::RULE_EFFECT => self.rule_effect(params).await,
            method::SET_OLD_CHUNK_WAIT => self.set_old_chunk_wait(params).await,
            method::INVITE => self.invite().await,
            method::JOIN => self.join(params).await,
            method::JOIN_FINISH => self.join_finish(op).await,
            method::APPROVE => self.approve(params).await,
            method::REFUSE => self.refuse(params).await,
            method::FILES => self.files(params).await,
            method::GET => self.get(params, op).await,
            method::RECOVER => self.recover(params, op).await,
            method::DEVICES => self.devices().await,
            method::STORES => self.stores().await,
            method::ALERTS => self.alert_list().await,
            method::PROBLEMS => self.problems(params).await,
            method::SHORT_FILES => self.short_files(params).await,
            method::ACTIVITY => self.activity(params).await,
            method::COST => self.cost(params).await,
            method::REMOVE_DEVICE => self.remove_device(params).await,
            method::RENAME_DEVICE => self.rename_device(params).await,
            method::REMOVE_STORE => self.remove_store(params).await,
            method::REVIEW => self.review(params).await,
            method::ANSWER => self.answer(params).await,
            method::PROTON_SIGN_IN => self.proton_sign_in(op).await,
            // `serve` answers these itself.
            method::SUBSCRIBE | method::START | method::CANCEL => Ok(Value::Null),
            other => Err(rpc_error(
                RpcError::METHOD_NOT_FOUND,
                Reason::UnknownMethod,
                format!("unknown method `{other}`"),
            )),
        }
    }

    async fn status(&self) -> Result<Value, RpcError> {
        let library = self.library.lock().await;
        let Some(library) = library.as_ref() else {
            return to_value(Status {
                protocol: PROTOCOL_VERSION,
                devices: 0,
                files: 0,
                trashed: 0,
                versions: 0,
                health: Health::NoLibrary,
                syncs: Vec::new(),
                stores: Vec::new(),
                alerts: Vec::new(),
                rule: None,
                unmeetable: None,
                rule_catching_up: false,
                files_short: 0,
                short: Vec::new(),
                unreached: None,
                questions: 0,
                skipped: 0,
                problems: Vec::new(),
                why_incomplete: Vec::new(),
                problems_total: 0,
                stopped: None,
                why_stopped: None,
                takeover: None,
                pinned: None,
                old_chunk_wait: None,
                joins_asked: Vec::new(),
                joins_out: self.joins.list(),
                events_seq: self.events_seq.load(Ordering::SeqCst),
                events_run: self.events_run.clone(),
            });
        };
        let questions = library.catalog.read(ReviewQueue).map_err(internal)?.len() as u64;
        let summary = library.catalog.read(Summary).map_err(internal)?;
        let stores = library.catalog.read(Stores).map_err(internal)?;
        let devices = library.catalog.read(Devices).map_err(internal)?;
        let rule = library.catalog.read(LibraryRule).map_err(internal)?;
        let now_ms = now_ms();
        let current = current_stores(&stores, &devices);
        let unmeetable = rule.and_then(|rule| unmeetable(rule, &current));
        // Read once, so the Alerts go by what the reply says, and before what is
        // out of reach, which is then as new as this.
        let rule_catching_up = rule_catching_up(library);
        // The first of the Files short, as `short_files` gives its first
        // page, against the Rule and Stores read above.
        let (out, placements) = out_and_placements(library, rule)?;
        let of = ShortOf {
            rule,
            stores: &stores,
            here: library.device,
            current: &current,
            out: &out,
            placements: &placements,
        };
        let (files_short, waiting, short) =
            short_of_rule(library, of, pages::Take::Page(SHORT_LISTED), None)?;
        let short = short.items;
        let (health, takeover) = self.health(library).map_err(internal)?;
        // Read once, so the Alerts and the Stores say the same (#401).
        let doing = library.health.stores();
        let alerts = self
            .alerts(
                library,
                AlertsOf {
                    stores: &stores,
                    doing: &doing,
                    unmet: rule.zip(unmeetable.as_ref()),
                    out: Some(&out),
                    catching_up: rule_catching_up,
                },
                now_ms,
            )
            .map_err(internal)?;
        to_value(Status {
            alerts,
            questions,
            skipped: library.folders.skipped_count(None),
            protocol: PROTOCOL_VERSION,
            devices: summary.devices,
            files: summary.files,
            trashed: summary.trashed,
            versions: summary.versions,
            health: health.health,
            syncs: syncs(library, devices),
            stores: self.stores_now(library, stores, &doing, now_ms)?,
            rule: rule.map(rule_of),
            unmeetable,
            rule_catching_up,
            files_short,
            short,
            unreached: (!out.versions.is_empty()).then(|| fridrive_protocol::Unreached {
                versions: out.versions.len() as u64,
                files: out.files.len() as u64,
                waiting,
                newest: out.newest,
                newest_trashed: out.newest_trashed,
                stores: (out.stores.iter())
                    .map(|(store, versions)| fridrive_protocol::HeldThere {
                        store: store.to_string(),
                        versions: *versions,
                    })
                    .collect(),
                gone: out.gone,
                newest_gone: out.newest_gone,
            }),
            problems: (health.why_incomplete.iter())
                .map(|p| p.what.clone())
                .collect(),
            why_incomplete: health.why_incomplete,
            problems_total: health.problems_total,
            stopped: health.stopped,
            why_stopped: health.why_stopped,
            takeover,
            pinned: library.health.pinned(),
            old_chunk_wait: library.health.old_chunk_wait(),
            joins_asked: joins_asked(library).map_err(internal)?,
            joins_out: self.joins.list(),
            // Read with the Library held, as events are sent (`events`).
            events_seq: self.events_seq.load(Ordering::SeqCst),
            events_run: self.events_run.clone(),
        })
    }

    /// Whether this Device records what it should, and what is wrong, as
    /// `status` and `Event::HealthChanged` say it, with the takeover that
    /// still waits for its code.
    fn health(&self, library: &Library) -> Result<(HealthNow, Option<Takeover>), String> {
        let (stopped, why_stopped) = library.stopped()?.unzip();
        let (problems, takeover) = self.wrong(library, why_stopped.as_ref())?;
        let health = if stopped.is_some() {
            Health::Stopped
        } else if problems.is_empty() {
            Health::Ok
        } else {
            Health::Incomplete
        };
        let problems_total = problems.len() as u64;
        let first = pages::take(
            pages::Take::First(PROBLEMS_LISTED),
            problems,
            Ok::<_, RpcError>,
            problem_cursor,
        )
        .map_err(|e| e.message)?;
        let now = HealthNow {
            health,
            why_incomplete: first.items,
            problems_total,
            stopped,
            why_stopped,
        };
        Ok((now, takeover))
    }

    /// Everything wrong on this Device, which stopped if `why_stopped` says
    /// so, in the order of `place`, with the takeover that still waits for
    /// its code.
    fn wrong(
        &self,
        library: &Library,
        why_stopped: Option<&Stop>,
    ) -> Result<(Vec<Problem>, Option<Takeover>), String> {
        let mut problems = library.folders.problems();
        // Said only until the removal itself was shown here.
        let known = why_stopped.is_some_and(|s| s.kind == StopKind::Removed);
        let removed_by = match known {
            true => Vec::new(),
            false => library.links.removed_by(),
        };
        for by in removed_by {
            problems.push(Problem {
                kind: ProblemKind::RemovedBy,
                path: None,
                device: Some(by.to_string()),
                what: format!(
                    "Device {} says this Device was removed from the Library; if so, it \
                     stops once it sees the removal, and can then join again as a new Device",
                    &by.to_string()[..8]
                ),
            });
        }
        let takeover = match library.pending_takeover() {
            Ok(pending) => {
                let takeover = library.takeover(pending)?;
                // While it waits, that others do not know this Device yet
                // is as it should be.
                if takeover.is_none() && why_stopped.is_none() {
                    for by in library.links.not_approved_by() {
                        // An approval may only be on its way there (#247).
                        if !library.catalog.apart_from(by).map_err(|e| e.to_string())? {
                            continue;
                        }
                        problems.push(Problem {
                            kind: ProblemKind::NotApprovedBy,
                            path: None,
                            device: Some(by.to_string()),
                            what: format!(
                                "Device {} says this Device is not approved in the Library, \
                                 and no Device it knows approved it, so the two do not sync",
                                &by.to_string()[..8]
                            ),
                        });
                    }
                }
                takeover
            }
            // Joining again, all a stopped Device can do, moves it aside.
            Err(_) if why_stopped.is_some() => None,
            // Said, never taken as none, and the rest of `status` still
            // answers (#225).
            Err(why) => {
                problems.push(Problem {
                    kind: ProblemKind::TakeoverUnreadable,
                    path: Some(takeover::path(&self.home)),
                    device: None,
                    what: format!(
                        "{why}; it holds what this recovered Device waited for before it \
                         takes over other Devices' Stores, so while it is there this Device \
                         releases no Copy from its Vault and writes to no other Device's Store"
                    ),
                });
                None
            }
        };
        problems.sort_by(|a, b| place(a).cmp(&place(b)));
        Ok((problems, takeover))
    }

    /// A page of everything wrong on this Device, in the order `status`
    /// lists the first of it (ADR 0026, point 16).
    async fn problems(&self, params: Value) -> Result<Value, RpcError> {
        let ProblemsPage { after, limit } = parse_or_default(params)?;
        let take = pages::Take::asked(true, limit)?;
        let after = after.as_deref().map(pages::bytes_of).transpose()?;
        let after = match after.as_deref() {
            None => None,
            Some([group, about @ .., kind]) => {
                Some((*group, Path::new(OsStr::from_bytes(about)), *kind))
            }
            Some(_) => return Err(pages::bad_cursor()),
        };
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        let why_stopped = library.stopped().map_err(internal)?.map(|(_, why)| why);
        let (mut problems, _) = (self.wrong(library, why_stopped.as_ref())).map_err(internal)?;
        problems.retain(|p| after.is_none_or(|after| place(p) > after));
        let page = pages::take(take, problems, Ok::<_, RpcError>, problem_cursor)?;
        to_value(ProblemList {
            problems: page.items,
            next: page.next,
            events_seq: self.events_seq.load(Ordering::SeqCst),
            events_run: self.events_run.clone(),
        })
    }

    /// Every Store, as `status` lists them (ADR 0026, point 16).
    async fn stores(&self) -> Result<Value, RpcError> {
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        let stores = library.catalog.read(Stores).map_err(internal)?;
        to_value(StoreList {
            stores: self.stores_now(library, stores, &library.health.stores(), now_ms())?,
            // Taken with the Library held, as `status` takes it.
            events_seq: self.events_seq.load(Ordering::SeqCst),
            events_run: self.events_run.clone(),
        })
    }

    /// The Alerts, as `status` lists them (ADR 0026, point 16).
    async fn alert_list(&self) -> Result<Value, RpcError> {
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        let stores = library.catalog.read(Stores).map_err(internal)?;
        let devices = library.catalog.read(Devices).map_err(internal)?;
        let rule = library.catalog.read(LibraryRule).map_err(internal)?;
        let current = current_stores(&stores, &devices);
        let unmeetable = rule.and_then(|rule| unmeetable(rule, &current));
        let doing = library.health.stores();
        let alerts = self
            .alerts(
                library,
                AlertsOf {
                    stores: &stores,
                    doing: &doing,
                    unmet: rule.zip(unmeetable.as_ref()),
                    out: None,
                    catching_up: rule_catching_up(library),
                },
                now_ms(),
            )
            .map_err(internal)?;
        to_value(AlertList {
            alerts,
            events_seq: self.events_seq.load(Ordering::SeqCst),
            events_run: self.events_run.clone(),
        })
    }

    /// A page of the Files short of the Rule, in the order `status` lists
    /// the first of them (ADR 0026, point 16).
    async fn short_files(&self, params: Value) -> Result<Value, RpcError> {
        let ShortFilesPage { after, limit } = parse_or_default(params)?;
        let take = pages::Take::asked(true, limit)?;
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        let rule = library.catalog.read(LibraryRule).map_err(internal)?;
        let stores = library.catalog.read(Stores).map_err(internal)?;
        let devices = library.catalog.read(Devices).map_err(internal)?;
        let current = current_stores(&stores, &devices);
        let (out, placements) = out_and_placements(library, rule)?;
        let of = ShortOf {
            rule,
            stores: &stores,
            here: library.device,
            current: &current,
            out: &out,
            placements: &placements,
        };
        let (_, _, page) = short_of_rule(library, of, take, after.as_deref())?;
        to_value(ShortFiles {
            files: page.items,
            next: page.next,
            events_seq: self.events_seq.load(Ordering::SeqCst),
            events_run: self.events_run.clone(),
        })
    }

    /// What was kept, day by day (ADR 0026, point 24).
    async fn activity(&self, params: Value) -> Result<Value, RpcError> {
        let ActivitySince { days } = parse(params)?;
        if days.is_empty() || days.len() > DAYS_MOST || !days.is_sorted() {
            return Err(invalid(
                Reason::BadParams,
                format!("`days` are 1 to {DAYS_MOST} times, the earliest first"),
            ));
        }
        let done = |done: fridrive_catalog::Done| Done {
            from_ms: done.from_ms,
            versions: done.versions,
            files: done.files,
            added: done.added,
            trashed: done.trashed,
            path: done.path,
            device: done.device.map(|d| d.to_string()),
        };
        let here = self.here().await?;
        // After a first walk that is every File.
        let activity = tokio::task::spawn_blocking(move || {
            here.catalog
                .read(fridrive_catalog::Activity { starts: days })
        })
        .await
        .map_err(internal)?
        .map_err(internal)?;
        to_value(Activity {
            all: done(activity.all),
            days: activity.spans.into_iter().map(done).collect(),
        })
    }

    /// `stores`, as `status` lists them (`listed`).
    fn stores_now(
        &self,
        library: &Library,
        stores: Vec<StoreRecord>,
        doing: &StoresHealth,
        now_ms: u64,
    ) -> Result<Vec<StoreStatus>, RpcError> {
        let stores = listed(library, stores).map_err(internal)?;
        let jobs = library.catalog.read(Jobs).map_err(internal)?;
        let vault_disk = vault_disk(&self.home);
        let spaces: Vec<Option<Space>> = (stores.iter())
            .map(|s| match &s.kind {
                StoreKind::Vault { device, .. } if *device == library.device => space(&self.home),
                // Not that of the disk an empty mountpoint is on.
                StoreKind::LocalDisk { path, .. } if here(&library.id, library.device, s) => {
                    space(path)
                }
                _ => None,
            })
            .collect();
        let mut statuses = self
            .store_statuses(library, stores, doing, &jobs, now_ms, |s| {
                own_disk(library, s, vault_disk.as_deref())
            })
            .map_err(internal)?;
        for (status, space) in statuses.iter_mut().zip(spaces) {
            status.space = space;
        }
        Ok(statuses)
    }

    /// The Alerts, the most pressing first: this Device's Stores failing,
    /// refusing its Catalog Copy, holding Copies that cannot be checked, or
    /// unreached for long, its Vault damaged
    /// and not mended, Files with no Copy left, and the Rule when the Stores
    /// cannot meet it.
    fn alerts(
        &self,
        library: &Library,
        of: AlertsOf<'_>,
        now_ms: u64,
    ) -> Result<Vec<Alert>, fridrive_catalog::Error> {
        let AlertsOf {
            stores,
            doing,
            unmet,
            out,
            catching_up,
        } = of;
        // Only this Device knows how its own Stores do.
        let mut alerts: Vec<Alert> = (stores.iter())
            .filter(|s| s.kind.device() == library.device)
            .filter_map(|s| {
                let failing = doing.alert(s.store)?;
                let store = match &s.kind {
                    StoreKind::Vault { .. } => "this Device's Vault".to_owned(),
                    kind => store_name(kind),
                };
                let what = match failing.kind {
                    FailingKind::Unchecked => format!("The Copies in {store} cannot be checked"),
                    _ => format!("Copies cannot be put in {store}"),
                };
                Some(Alert {
                    id: format!("store_failing:{}", s.store),
                    kind: AlertKind::StoreFailing,
                    what,
                    since_ms: failing.since_ms,
                    why: failing.why,
                    store: Some(s.store.to_string()),
                    data: AlertData::default(),
                })
            })
            .collect();
        // Only this Device puts its Catalog Copy in its own Stores.
        alerts.extend(
            (stores.iter())
                .filter(|s| s.kind.device() == library.device)
                .filter(|s| !matches!(s.kind, StoreKind::Vault { .. }))
                .filter_map(|s| {
                    let (since_ms, why) = doing.catalog_alert(s.store)?;
                    Some(Alert {
                        id: format!("catalog_copy_failing:{}", s.store),
                        kind: AlertKind::CatalogCopyFailing,
                        what: format!("The Catalog cannot be put in {}", store_name(&s.kind)),
                        since_ms,
                        why: format!(
                            "{why}. The Copies put there since do not count until it is, \
                             and the Library cannot be recovered from it with the changes \
                             since"
                        ),
                        store: Some(s.store.to_string()),
                        data: AlertData::default(),
                    })
                }),
        );
        // Only this Device checks its own Stores.
        alerts.extend(
            (stores.iter())
                .filter(|s| s.kind.device() == library.device)
                .filter_map(|s| {
                    let unchecked = doing.unchecked_alert(s.store)?;
                    let copies = match unchecked.copies {
                        1 => "1 Copy".to_owned(),
                        n => format!("{n} Copies"),
                    };
                    Some(Alert {
                        id: format!("copies_unchecked:{}", s.store),
                        kind: AlertKind::CopiesUnchecked,
                        what: format!("{copies} in {} cannot be checked", store_name(&s.kind)),
                        since_ms: unchecked.since_ms,
                        why: format!(
                            "the Catalog Copy there that says which packs they need does not \
                             read ({}). Such Copies do not count until it does; what the Rule lacks \
                             without them is copied again after a day, from another Copy where \
                             there is one. Nothing there is deleted. If something was deleted \
                             from that Store, as into Proton Drive's trash, putting it back may \
                             end this",
                            unchecked.why
                        ),
                        store: Some(s.store.to_string()),
                        data: AlertData {
                            unchecked: Some(unchecked.copies),
                            ..AlertData::default()
                        },
                    })
                }),
        );
        alerts.extend(retiring_alerts(library.device, stores, doing, now_ms));
        // Only this Device reads its own Vault.
        if let Some(damaged) = library.health.vault_damaged() {
            let mending = match damaged.unmended {
                true => "no Store holds them whole to mend them from",
                false => "they are mended once a Store holding them whole answers",
            };
            alerts.push(Alert {
                id: "vault_damaged".into(),
                kind: AlertKind::VaultDamaged,
                what: "Versions in this Device's Vault are damaged".into(),
                since_ms: damaged.since_ms,
                why: format!(
                    "{} of its packs no longer read whole on this disk, and {mending}; the \
                     Copies here of {} Versions are recorded lost meanwhile, and copied again \
                     from their other Copies where there are any",
                    damaged.packs, damaged.lost
                ),
                store: Some(library.vault_store.to_string()),
                data: AlertData {
                    lost: Some(damaged.lost),
                    packs: Some(damaged.packs),
                    unmended: Some(damaged.unmended),
                    ..AlertData::default()
                },
            });
        }
        let any = match out {
            Some(out) => out.newest > 0,
            None => library.catalog.read(WithoutCopy)?,
        };
        if let Some(since_ms) = self.no_copy_for_long(library, any, catching_up, now_ms)? {
            let alone = library.catalog.read(Devices)?.len() == 1;
            // Counted only now, as that takes long where all is lost.
            alerts.extend(match out {
                Some(out) => no_copy(out, alone, since_ms),
                None => no_copy(&library.catalog.read(OutOfReach)?, alone, since_ms),
            });
        }
        let mut since = self.unmeetable_since.lock().expect("never poisoned");
        match unmet {
            Some((rule, have)) => alerts.push(Alert {
                id: "rule_unmeetable".into(),
                kind: AlertKind::RuleUnmeetable,
                what: "The Library's Stores cannot meet the Rule".into(),
                since_ms: *since.get_or_insert(now_ms),
                why: unmet_parts(rule, have),
                store: None,
                data: AlertData {
                    rule: Some(rule_of(rule)),
                    unmeetable: Some(have.clone()),
                    ..AlertData::default()
                },
            }),
            None => *since = None,
        }
        drop(since);
        alerts.sort_by_key(|a| a.since_ms);
        Ok(alerts)
    }

    /// Since when Files have had no Copy left of their newest Version, once
    /// that is `NO_COPY_AFTER` on end; `any` says whether some have none now.
    /// It is timed from call to call, so this is called after every change
    /// (`events::publish`). Never while this Device is `catching_up` after joining,
    /// as the Copies of what it has may be yet to come, nor once it stopped:
    /// then it hears of no Copy made since, and what to do is to join again.
    fn no_copy_for_long(
        &self,
        library: &Library,
        any: bool,
        catching_up: bool,
        now_ms: u64,
    ) -> Result<Option<u64>, fridrive_catalog::Error> {
        let any = any && !catching_up && library.catalog.stopped()?.is_none();
        let mut since = self.no_copy_since.lock().expect("never poisoned");
        if !any {
            *since = None;
            return Ok(None);
        }
        let (since_ms, began) = *since.get_or_insert((now_ms, std::time::Instant::now()));
        let after = mover::ms_from_env("FRIDRIVE_NO_COPY_MS", NO_COPY_AFTER);
        Ok((began.elapsed() >= after).then_some(since_ms))
    }

    /// Each of `stores`, those `listed` gives, and how it is doing.
    fn store_statuses(
        &self,
        library: &Library,
        stores: Vec<StoreRecord>,
        doing: &StoresHealth,
        jobs: &[fridrive_catalog::Job],
        now_ms: u64,
        mut own_disk: impl FnMut(&StoreRecord) -> bool,
    ) -> Result<Vec<StoreStatus>, fridrive_catalog::Error> {
        let last_copies = library.catalog.read(LastCopies)?;
        let waiting = library.catalog.read(Waiting)?;
        let unreached = library.catalog.read(Unreached)?;
        let removed = library.catalog.read(Removed)?;
        Ok(stores
            .into_iter()
            .map(|s| {
                let (media, offsite) = (media(s.media), s.kind.offsite());
                let own_disk = own_disk(&s);
                let (kind, device) = match s.kind {
                    StoreKind::Vault { device, .. } => (StoreEntry::Vault, device),
                    StoreKind::LocalDisk { path, device } => {
                        (StoreEntry::LocalDisk { path }, device)
                    }
                    StoreKind::Proton { folder, device } => (StoreEntry::Proton { folder }, device),
                };
                let here = device == library.device;
                let to_put: Vec<_> = (jobs.iter())
                    .filter(|j| matches!(j.kind, JobKind::Copy { store, .. } if store == s.store))
                    .collect();
                StoreStatus {
                    id: s.store.to_string(),
                    copies_to_put: to_put.len() as u64,
                    copies_waiting: waiting.iter().filter(|w| w.store == s.store).count() as u64,
                    putting: to_put
                        .iter()
                        .any(|j| j.claim.is_some_and(|(_, until)| until > now_ms)),
                    kind,
                    device: (!here).then(|| device.to_string()),
                    device_removed: removed.contains(&device),
                    copies_unreached: (unreached.iter())
                        .filter(|(_, store)| *store == s.store)
                        .count() as u64,
                    last_copy_ms: last_copies.get(&s.store).copied(),
                    // Only this Device knows how its own Stores do.
                    failing: here.then(|| doing.store(s.store)).flatten(),
                    unchecked: here.then(|| doing.unchecked(s.store)).flatten(),
                    media,
                    offsite,
                    own_disk,
                    space: None,
                }
            })
            .collect())
    }

    async fn init(&self) -> Result<Value, RpcError> {
        let mut library = self.library.lock().await;
        if library.is_none() {
            *library = Some(Library::create(&self.home).await.map_err(internal)?);
            self.library_set.notify_one();
        }
        let library = library.as_ref().expect("set above");
        let Some(phrase) = library.unseen_phrase().map_err(internal)? else {
            return Err(library_exists());
        };
        let check = phrase_check::pick(phrase.len()).map_err(internal)?;
        *self.phrase_check.lock().unwrap_or_else(|e| e.into_inner()) = check.clone();
        let mut init = Init {
            recovery_phrase: phrase.to_vec(),
            check,
        };
        let reply = to_value(&init);
        zeroize::Zeroize::zeroize(&mut init.recovery_phrase);
        reply
    }

    /// Watches a folder and records its Files. It never stops on a cancel
    /// (`operation`): the folder is watched from the moment it is asked.
    async fn add(&self, params: Value, op: &Op) -> Result<Value, RpcError> {
        let Add { folder } = parse(params)?;
        let folder = a_folder(&folder)?;
        let home = std::fs::canonicalize(&self.home).map_err(internal)?;
        if folder.starts_with(&home) {
            return Err(invalid(
                Reason::OwnStorage,
                format!("{} is FriDrive's own storage", folder.display()),
            )
            .path(&folder));
        }
        let adding = {
            let library = self.library.lock().await;
            let library = library.as_ref().ok_or_else(no_library)?;
            let stores = library.catalog.read(Stores).map_err(internal)?;
            for store in stores {
                if let StoreKind::LocalDisk { path, .. } = &store.kind
                    && overlap(&folder, path)
                {
                    return Err(invalid(
                        Reason::OverlapsStore,
                        format!(
                            "{} overlaps the Store {}; a Store's packs are not Files",
                            folder.display(),
                            path.display()
                        ),
                    )
                    .store(store.store)
                    .path(path));
                }
            }
            // Under the lock, so `add_store` sees this folder from now on.
            library.folders.add(folder.clone())
        };
        // Not held while the folder is scanned, so other calls are answered.
        op.tell(Step::Scanning, None, None);
        adding.await.map_err(internal)?;
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        let files = library.catalog.read(fridrive_catalog::Files);
        to_value(watched(&library.folders, &files.map_err(internal)?, folder))
    }

    /// Every watched folder, by path.
    async fn watched_folders(&self) -> Result<Value, RpcError> {
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        let files = (library.catalog.read(fridrive_catalog::Files)).map_err(internal)?;
        let folders = library.folders.added().into_iter();
        to_value(FolderList {
            folders: folders
                .map(|folder| watched(&library.folders, &files, folder))
                .collect(),
        })
    }

    /// Stops watching a folder. What the Library has of it stays as it is.
    async fn remove_folder(&self, params: Value) -> Result<Value, RpcError> {
        let RemoveFolder { folder } = parse(params)?;
        let folders = self.folders().await?;
        // By the path it is listed at first: a link there now, or in one of
        // the folders it is in, leads elsewhere, maybe to another watched one.
        let folder = match folders.added().into_iter().find(|f| *f == folder) {
            Some(folder) => folder,
            None => resolved(&folder)?,
        };
        // The Library is not held while a scan is waited for.
        let removed = folders.remove(folder.clone()).await?;
        let inner: Vec<PathBuf> = (folders.added().into_iter())
            .filter(|f| f.starts_with(&folder) && *f != folder)
            .collect();
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        let files = (library.catalog.read(fridrive_catalog::Files))
            .map_err(internal)?
            .iter()
            .filter(|f| f.path.starts_with(&folder))
            .filter(|f| !inner.iter().any(|inner| f.path.starts_with(inner)))
            .count() as u64;
        to_value(Unwatched {
            folder,
            files,
            missing: removed.missing,
            within: removed.within,
            within_missing: removed.within_missing,
            inner,
        })
    }

    /// A page of what the watched folders hold that is not recorded.
    async fn skipped(&self, params: Value) -> Result<Value, RpcError> {
        let SkippedPage {
            folder,
            after,
            limit,
        } = parse_or_default(params)?;
        let take = pages::Take::asked(true, limit)?;
        let after = match after.as_deref() {
            None => None,
            Some(after) => Some(PathBuf::from(std::ffi::OsString::from_vec(
                pages::bytes_of(after)?,
            ))),
        };
        let folder = folder.as_deref().map(resolved).transpose()?;
        let folders = self.folders().await?;
        if let Some(folder) = &folder
            && !folders.added().contains(folder)
        {
            return Err(rpc_error(
                RpcError::NOT_FOUND,
                Reason::NotInWatchedFolder,
                format!("{} is not a watched folder", folder.display()),
            )
            .path(folder));
        }
        let page = pages::take(
            take,
            folders.skipped(folder.as_deref(), after, take.reading()),
            Ok::<_, RpcError>,
            |entry| pages::bytes_cursor(entry.path.as_os_str().as_bytes()),
        )?;
        to_value(Skipped {
            entries: page.items,
            next: page.next,
        })
    }

    async fn versions(&self, params: Value) -> Result<Value, RpcError> {
        let VersionsOf {
            file: path,
            id,
            after,
            limit,
        } = parse(params)?;
        let take = pages::Take::asked(after.is_some(), limit)?;
        let by_path = match (&id, path.as_os_str().is_empty()) {
            (None, false) => Some(resolved(&path)?),
            (Some(_), true) => None,
            _ => {
                return Err(invalid(
                    Reason::BadParams,
                    "give the File's path or its id, one of them",
                ));
            }
        };
        let folders = self.folders().await?;
        let held = match &by_path {
            Some(path) => folders.held_at(path).map_err(internal)?,
            None => None,
        };
        let library = self.library.lock().await;
        let catalog = &library.as_ref().ok_or_else(no_library)?.catalog;
        let file = match &by_path {
            Some(path) => get::at(catalog, path, held).map_err(internal)?,
            None => id.and_then(|id| id.parse::<FileId>().ok()),
        };
        let not_found = || match &by_path {
            Some(path) => rpc_error(
                RpcError::NOT_FOUND,
                Reason::NoSuchFile,
                format!("FriDrive has no File at {}", path.display()),
            )
            .path(path),
            None => rpc_error(
                RpcError::NOT_FOUND,
                Reason::NoSuchFile,
                "FriDrive has no File with that id",
            ),
        };
        let file = file.ok_or_else(not_found)?;
        let record = catalog
            .read(Get(file))
            .map_err(internal)?
            .ok_or_else(not_found)?;
        let versions = catalog.read(Versions(file)).map_err(internal)?;
        let mut holders = catalog.read(HoldersOf(file)).map_err(internal)?;
        let mut out: HashMap<_, _> = (catalog.read(OutOfReachOf(file)).map_err(internal)?)
            .into_iter()
            .collect();
        let joined = catalog.read(Joined(file)).map_err(internal)?;
        let on_disk = on_disk(&folders, catalog, joined, &record)?;
        let on_disk_version = (on_disk.as_ref())
            .and_then(|path| std::fs::symlink_metadata(path).ok())
            .and_then(|meta| folders::looks_like(&meta, &versions))
            .map(|v| v.version.to_string());
        // Once at no path, it is where its newest Version was made.
        let path = (record.path.or(by_path))
            .or_else(|| versions.last().map(|v| v.path.clone()))
            .unwrap_or_default();
        // A Version is never taken out of history, and a new one goes at
        // its end, so the last Version given marks where a page ends.
        let from = match &after {
            None => 0,
            Some(after) => {
                1 + (versions.iter())
                    .position(|v| v.version.to_string() == *after)
                    .ok_or_else(pages::bad_cursor)?
            }
        };
        let page = pages::take(
            take,
            versions.into_iter().skip(from),
            |v| {
                Ok::<_, RpcError>(VersionEntry {
                    id: v.version.to_string(),
                    recorded_ms: v.recorded_ms,
                    size: v.size,
                    path: v.path,
                    device: v.recorded_by.map(|d| d.to_string()),
                    stores: Some(
                        (holders.remove(&v.version).unwrap_or_default().iter())
                            .map(StoreId::to_string)
                            .collect(),
                    ),
                    unreached: (out.remove(&v.version))
                        .map(|held| held.iter().map(StoreId::to_string).collect()),
                })
            },
            |v| v.id.clone(),
        )?;
        to_value(FileVersions {
            id: joined.to_string(),
            path,
            trashed_ms: record.trashed_ms,
            on_disk,
            on_disk_version,
            versions: page.items,
            next: page.next,
        })
    }

    async fn restore(&self, params: Value) -> Result<Value, RpcError> {
        let Restore {
            file,
            at_ms,
            version,
            id,
            newest,
        } = parse(params)?;
        let pick = match (at_ms, version) {
            (Some(at_ms), None) => Pick::At(at_ms),
            (None, Some(version)) => Pick::Version(version),
            _ => {
                return Err(invalid(
                    Reason::BadParams,
                    "give the Version's id or a time, one of them",
                ));
            }
        };
        let file = resolved(&file)?;
        // Not held while restoring, so other calls are answered.
        let folders = self.folders().await?;
        match folders.restore(file, pick, Only { id, newest }).await {
            Ok(restored) => to_value(restored),
            Err(RestoreError::Refused(error)) => Err(error),
            Err(RestoreError::Failed(why)) => Err(internal(why)),
        }
    }

    async fn add_store(&self, params: Value) -> Result<Value, RpcError> {
        let AddStore { folder, same_disk } = parse(params)?;
        let folder = a_folder(&folder)?;
        let home = std::fs::canonicalize(&self.home).map_err(internal)?;
        if overlap(&folder, &home) {
            return Err(own_storage(&folder, &home));
        }
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        if let Some(watched) = library
            .folders
            .added()
            .into_iter()
            .find(|watched| overlap(&folder, watched))
        {
            return Err(invalid(
                Reason::OverlapsWatchedFolder,
                format!(
                    "{} overlaps the watched folder {}; a Store's packs are not Files",
                    folder.display(),
                    watched.display()
                ),
            )
            .path(watched));
        }
        let kind = StoreKind::LocalDisk {
            device: library.device,
            path: folder.clone(),
        };
        let stores = library.catalog.read(Stores).map_err(internal)?;
        if let Some(there) = stores.iter().find(|s| s.kind == kind) {
            self.record_media(library).await;
            return self.store_added(library, there.store, true);
        }
        // The Store this Library already knows in this folder, when its
        // drive is now mounted somewhere else.
        let marked: Option<StoreId> = fridrive_store::LocalDisk::id_in(&folder)
            .map_err(store_error)?
            .and_then(|marker| {
                let (library_id, store) = marker.split_once(' ')?;
                (library_id == library.id).then_some(store.parse().ok()?)
            });
        let place = folder.display().to_string();
        let retired = library.catalog.read(RetiredStores).map_err(internal)?;
        if let Some(m) = marked.filter(|m| retired.contains(m)) {
            return Err(retired_place(&place, m));
        }
        let devices = library.catalog.read(Devices).map_err(internal)?;
        // A Store whose Device was removed is taken over, Copies and all
        // (#127); a current Device's is its own (ADR 0022 P3).
        let taken = match reached_elsewhere(&stores, marked, library.device) {
            Some(device) if devices.contains(&device) => {
                return Err(already_a_store(&place, marked, device));
            }
            Some(_) => marked,
            None => None,
        };
        let moved = marked.filter(|marked| {
            stores.iter().any(|s| {
                s.store == *marked
                    && matches!(s.kind, StoreKind::LocalDisk { device, .. } if device == library.device)
            })
        });
        // This Device's other local-disk Stores.
        let others: Vec<(StoreId, &Path)> = stores
            .iter()
            .filter(|s| Some(s.store) != moved)
            .filter_map(|s| match &s.kind {
                StoreKind::LocalDisk { device, path } if *device == library.device => {
                    Some((s.store, path.as_path()))
                }
                _ => None,
            })
            .collect();
        if let Some((store, other)) = others.iter().find(|(_, other)| overlap(&folder, other)) {
            return Err(invalid(
                Reason::OverlapsStore,
                format!(
                    "{} overlaps the Store {}",
                    folder.display(),
                    other.display()
                ),
            )
            .store(store)
            .path(other));
        }
        // The system disk counts too: an external drive's mountpoint left
        // empty when it is unplugged is a folder there. A Store that is not
        // reachable now is not compared.
        let disk = disk::of(&folder).map_err(internal)?;
        let mut shared = vec![disk::of(&home).map_err(internal)?];
        shared.push(disk::of(Path::new("/")).map_err(internal)?);
        shared.extend(others.iter().filter_map(|(_, other)| disk::of(other).ok()));
        if !same_disk && shared.contains(&disk) {
            return Err(invalid(
                Reason::SameDisk,
                format!(
                    "{} is on the same disk as this Device's Vault, its system or \
                     another Store, so its Copies would not survive that disk \
                     failing; to add it anyway, ask for a Store on the same disk",
                    folder.display()
                ),
            )
            .path(&folder));
        }
        let (store, fact) = match (moved, taken) {
            (Some(store), _) => (
                store,
                Fact::StoreMoved {
                    store,
                    path: folder,
                },
            ),
            (None, Some(store)) => (
                store,
                Fact::StoreReached {
                    store,
                    device: library.device,
                    path: folder,
                },
            ),
            (None, None) => {
                // A marker this Library wrote for a Store it never recorded
                // (the Agent stopped in between) is taken up again.
                let unrecorded = marked.filter(|m| !stores.iter().any(|s| s.store == *m));
                if let Some(m) = unrecorded {
                    minted_by_another(m, library.device, &devices, &place)?;
                }
                let store = unrecorded.unwrap_or_else(|| mint_store(library.device));
                let marker = format!("{} {store}", library.id);
                fridrive_store::LocalDisk::create(folder, &marker).map_err(store_error)?;
                (store, Fact::StoreAdded { store, kind })
            }
        };
        library
            .catalog
            .record(Origin::User, vec![fact])
            .await
            .map_err(internal)?;
        self.record_media(library).await;
        self.store_added(library, store, false)
    }

    /// Records the kind of media of each local-disk Store this Device
    /// reaches where the Catalog counts it otherwise (`media_changes`), as
    /// one added with `same_disk` or moved off the Vault's disk, so the
    /// reply and the Rule count it at once. Not recorded, the Store is
    /// added all the same, and the Mover's next look at the Stores records
    /// it.
    async fn record_media(&self, library: &Library) {
        let vault_disk = vault_disk(&self.home);
        let recorded = match library.catalog.read(Stores) {
            Ok(stores) => {
                let media =
                    media_changes(&library.id, library.device, &stores, vault_disk.as_deref());
                match media.is_empty() {
                    true => Ok(()),
                    false => library.catalog.record(Origin::User, media).await.map(drop),
                }
            }
            Err(e) => Err(e),
        };
        if let Err(e) = recorded {
            eprintln!("fridrive-agent: cannot record the Stores' kinds of media: {e}");
        }
    }

    /// What `add_store` and `add_proton_store` return: the Store `store`
    /// as `status` lists it, whether it was `already_there`, and the Rule
    /// with what it still needs.
    fn store_added(
        &self,
        library: &Library,
        store: StoreId,
        already_there: bool,
    ) -> Result<Value, RpcError> {
        let stores = library.catalog.read(Stores).map_err(internal)?;
        let devices = library.catalog.read(Devices).map_err(internal)?;
        let rule = library.catalog.read(LibraryRule).map_err(internal)?;
        let unmeetable = rule.and_then(|rule| unmeetable(rule, &current_stores(&stores, &devices)));
        let added = stores.into_iter().filter(|s| s.store == store).collect();
        let store = self
            .stores_now(library, added, &library.health.stores(), now_ms())?
            .pop()
            .ok_or_else(|| internal("the Store added is not recorded"))?;
        to_value(StoreAdded {
            store,
            rule: rule.map(rule_of),
            unmeetable,
            already_there,
        })
    }

    /// Adds a folder in Proton Drive as a Store this Device reaches. The
    /// Proton Drive CLI is run without the Library held: each call takes
    /// seconds.
    /// Adds a folder in Proton Drive as a Store. A cancel stops it until
    /// it starts making the folder and its marker, or takes over a
    /// Store; nothing is made or recorded before then.
    async fn add_proton_store(&self, params: Value, op: &Op) -> Result<Value, RpcError> {
        let AddProtonStore { folder } = parse(params)?;
        let (id, device, stores, devices, retired) = {
            let library = self.library.lock().await;
            let library = library.as_ref().ok_or_else(no_library)?;
            let stores = library.catalog.read(Stores).map_err(internal)?;
            let devices = library.catalog.read(Devices).map_err(internal)?;
            let retired = library.catalog.read(RetiredStores).map_err(internal)?;
            (library.id.clone(), library.device, stores, devices, retired)
        };
        let kind = StoreKind::Proton {
            device,
            folder: folder.clone(),
        };
        if let Some(there) = stores.iter().find(|s| s.kind == kind) {
            let library = self.library.lock().await;
            let library = library.as_ref().ok_or_else(no_library)?;
            return self.store_added(library, there.store, true);
        }
        let cli = reached::proton_cli();
        let (library_id, recorded) = (id.clone(), stores.clone());
        op.tell(Step::ReachingStore, None, None);
        let op_now = op.clone();
        let added = tokio::task::spawn_blocking(move || {
            // A marker this Library wrote for a Store it never recorded
            // (the Agent stopped in between) is taken up again.
            let marked =
                fridrive_store::ProtonDrive::id_in(cli.clone(), &folder)?.and_then(|marker| {
                    let (of, store) = marker.split_once(' ')?;
                    (of == library_id).then(|| store.parse::<StoreId>().ok())?
                });
            let place = format!("{folder} in Proton Drive");
            if let Some(m) = marked.filter(|m| retired.contains(m)) {
                return Ok(Err(retired_place(&place, m)));
            }
            // A Store whose Device was removed is taken over, Copies and
            // all (#127); a current Device's is its own (ADR 0022 P3).
            match (reached_elsewhere(&recorded, marked, device), marked) {
                (Some(other), _) if devices.contains(&other) => {
                    return Ok(Err(already_a_store(&place, marked, other)));
                }
                (Some(_), Some(taken)) => {
                    // Recorded once this returns, whatever comes after.
                    if let Err(stopped) = op_now.gate.commit() {
                        return Ok(Err(stopped.into()));
                    }
                    return Ok(Ok((taken, true)));
                }
                _ => {}
            }
            let unrecorded =
                marked.filter(|m| !recorded.iter().any(|s: &StoreRecord| s.store == *m));
            if let Some(m) = unrecorded
                && let Err(e) = minted_by_another(m, device, &devices, &place)
            {
                return Ok(Err(e));
            }
            let store = unrecorded.unwrap_or_else(|| mint_store(device));
            // Made and recorded from here on, whatever comes after.
            if let Err(stopped) = op_now.gate.commit() {
                return Ok(Err(stopped.into()));
            }
            op_now.tell(Step::CreatingStore, None, None);
            fridrive_store::ProtonDrive::create(
                cli,
                &folder,
                &reached::marker(&library_id, store),
            )?;
            Ok(Ok((store, false)))
        });
        // Looking at the folder leaves nothing behind: it is let go on a
        // cancel, and stops before making anything.
        let (store, taken) = op
            .gate
            .until(added)
            .await?
            .map_err(internal)?
            .map_err(store_error)??;
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        if library.id != id {
            return Err(rpc_error(
                RpcError::INTERNAL,
                Reason::LibraryChanged,
                "the Library changed while the Store was added",
            ));
        }
        let fact = match (taken, kind) {
            (true, StoreKind::Proton { device, folder }) => Fact::ProtonReached {
                store,
                device,
                folder,
            },
            (_, kind) => Fact::StoreAdded { store, kind },
        };
        library
            .catalog
            .record(Origin::User, vec![fact])
            .await
            .map_err(internal)?;
        self.store_added(library, store, false)
    }

    /// Signs the Proton Drive CLI in (`sign_in`); needs no Library, as a
    /// Device recovered from Proton Drive signs in before it has one. A
    /// Store left out while signed out is tried again at once.
    /// Refused as a plain call, which could not tell the page to sign in
    /// at, so a client would wait on a browser that never opened.
    async fn proton_sign_in(&self, op: &Op) -> Result<Value, RpcError> {
        if !op.is_started() {
            return Err(rpc_error(
                RpcError::INVALID_PARAMS,
                Reason::StartOnly,
                "proton_sign_in runs only as an operation, by `start`, which tells the page to sign in at",
            ));
        }
        sign_in::sign_in(&fridrive_protocol::proton_cli(), op).await?;
        if let Some(library) = self.library.lock().await.as_ref() {
            library.try_stores_now();
        }
        Ok(Value::Null)
    }

    async fn set_rule(&self, params: Value) -> Result<Value, RpcError> {
        let (rule, seen) = rule_asked(params)?;
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        // As it was shown, it may have been set anew elsewhere since.
        let at_home = match &seen {
            Some(_) => library.folders.at_home().map_err(internal)?,
            None => HashSet::new(),
        };
        let heard_of = library.links.heard_of().map_err(internal)?;
        decide(&library.catalog, |view| {
            if seen.is_some() {
                let now = rule_effect(view, library, &heard_of, &at_home, rule)?;
                as_seen(&seen, &now.seen)?;
            }
            let set = Fact::RuleSet {
                min_copies: rule.min_copies,
                media: rule.media,
                offsite: rule.offsite,
            };
            Ok((vec![set], ()))
        })
        .await?;
        to_value(RuleSet {
            older_fridrive_holds_back: !rule.older_fridrive_reads(),
        })
    }

    /// What setting a Rule would do, for the person to see before they
    /// decide on it; `set_rule` takes `RuleEffect::seen` back.
    async fn rule_effect(&self, params: Value) -> Result<Value, RpcError> {
        let (rule, _) = rule_asked(params)?;
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        let at_home = library.folders.at_home().map_err(internal)?;
        let heard_of = library.links.heard_of().map_err(internal)?;
        let effect =
            (library.catalog).look(|view| rule_effect(view, library, &heard_of, &at_home, rule))?;
        to_value(effect)
    }

    /// Keeps how long after the Catalog is shown whole the Vault waits
    /// before it frees old pinned chunks (ADR 0027). At least a day: a
    /// rollback the proof missed needs time to show.
    async fn set_old_chunk_wait(&self, params: Value) -> Result<Value, RpcError> {
        let wait: OldChunkWait = parse(params)?;
        let days = match wait {
            OldChunkWait { never: true, .. } => None,
            OldChunkWait { days, .. }
                if (OldChunkWait::MIN_DAYS..=OldChunkWait::MAX_DAYS).contains(&days) =>
            {
                Some(days)
            }
            _ => {
                let mut err = invalid(
                    Reason::BadOldChunkWait,
                    format!(
                        "the wait is from {} to {} days, or never",
                        OldChunkWait::MIN_DAYS,
                        OldChunkWait::MAX_DAYS
                    ),
                );
                if let Some(data) = err.data.as_mut() {
                    data.days_range = Some(fridrive_protocol::DaysRange {
                        min: OldChunkWait::MIN_DAYS,
                        max: OldChunkWait::MAX_DAYS,
                        default: OldChunkWait::DEFAULT.days,
                    });
                }
                return Err(err);
            }
        };
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        let vault = library.vault.clone();
        // A write may hold the Vault a while.
        tokio::task::spawn_blocking(move || {
            let mut vault = vault.lock().unwrap_or_else(|p| p.into_inner());
            vault.set_old_chunk_wait(days)
        })
        .await
        .map_err(internal)?
        .map_err(internal)?;
        let wait = library::old_chunk_wait(days);
        library.health.set_old_chunk_wait(wait);
        // The Mover tries again with it now.
        library.try_stores_now();
        to_value(wait)
    }

    async fn invite(&self) -> Result<Value, RpcError> {
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        to_value(library.links.invite().await.map_err(internal)?)
    }

    /// Asks another Device to let this one join its Library; replies with
    /// the code once that Device holds the request. A request already out
    /// is dropped, but for a recovered Device's wait to be approved (ADR
    /// 0023): the Device asked may have approved it already, giving up its
    /// Stores, so that wait runs on, no longer waited for, and takes them
    /// over once it learns of the approval (#175). A Library that stopped
    /// joins again as a new Device, in place of the old one (ADR 0010). So
    /// does one that joined but never learned whether it was approved: the
    /// Device asked removes it, even one that holds no approval of it yet,
    /// so none that arrives later lets it in.
    async fn join(&self, params: Value) -> Result<Value, RpcError> {
        let Join { ticket } = parse(params)?;
        let mut joining = self.joining.lock().await;
        wait_for_test("FRIDRIVE_TEST_JOIN_WAIT_FILE").await;
        // The request still out is dropped, but a takeover wait (#175). It
        // stays the one `join_finish` names until a new request is out, so
        // a `join` that fails first leaves it, and how it ended, as it was.
        if let Some(earlier) = joining.as_ref()
            && !earlier.takeover
            && self.joins.outcome(earlier.id).is_none()
        {
            earlier.waiting.abort();
            let took_place = "a new request to join took its place";
            self.joins
                .ended(earlier.id, Err(join_failed(took_place.into())));
        }
        let keep = joining.as_ref().map(|e| e.id);
        let asked = self.ask_approval(&ticket, keep).await?;
        if let Some(asked) = asked {
            let code = asked.code.clone();
            *joining = Some(asked.waiting);
            return to_value(JoinCode {
                code,
                replaces: None,
                recovered: true,
            });
        }
        let device_key = library::random_key().map_err(internal)?;
        let new = DeviceKey::from_bytes(&device_key).device();
        // The Device replaced, its signature, and, when it stopped, how it
        // reaches the others.
        let replacing = match self.library.lock().await.as_ref() {
            None => {
                Library::can_found(&self.home).map_err(internal)?;
                None
            }
            Some(library) if library.stopped().map_err(internal)?.is_some() => Some((
                library.device,
                library.replaced_by(new),
                Some(library.links.clone()),
            )),
            Some(library) if library.never_approved().map_err(internal)? => {
                Some((library.device, library.replaced_by(new), None))
            }
            Some(_) => return Err(library_exists()),
        };
        let stopped = replacing
            .as_ref()
            .is_some_and(|(_, _, links)| links.is_some());
        let replacing = match replacing {
            None => None,
            Some((old, signed, links)) => {
                // So the Device asked holds every change this one made
                // before it removes it.
                if let Some(links) = links
                    && let Ok(to) = link::ticket_addr(&ticket)
                    && let Err(e) = links.sync_with(to).await
                {
                    eprintln!("fridrive-agent: {e}");
                }
                Some((old, signed))
            }
        };
        let old = replacing.map(|(old, _)| old);
        let to = link::ticket_addr(&ticket).map_err(join_failed)?;
        // The requests that ended are no longer listed once a new one is
        // made; a `join` refused before keeps them.
        self.joins.clear(keep);
        let id = self.joins.asked(DeviceId(*to.id.as_bytes()), old, false);
        let _gone = self.joins.guard(id, operations::cancelled());
        let asked = match link::Joining::ask(&device_key, &ticket, replacing).await {
            Ok(asked) => asked,
            Err(why) => {
                let error = join_failed(why);
                self.joins.ended(id, Err(error.clone()));
                return Err(error);
            }
        };
        let code = asked.code.clone();
        self.joins.waiting(id, &code);
        self.joins.clear(Some(id));
        let replaces = replacing.map(|(old, _)| old);
        let (home, slot) = (self.home.clone(), self.library.clone());
        let library_set = self.library_set.clone();
        let (home_again, slot_again) = (home.clone(), slot.clone());
        let gate = operations::Gate::new();
        let handed_over = gate.clone();
        let work = async move {
            let to = asked.to.clone();
            let ((links, aside), heard) = asked
                .finish(async |handed: link::Handed| {
                    // The Library is made from here on, whatever comes
                    // after; a cancel before drops the request instead.
                    // The Device asked records nothing until this one says
                    // it took the Library (`link::hand_over`), which it
                    // does only past here, so a cancel changes nothing
                    // there either.
                    handed_over
                        .commit()
                        .map_err(|_| "cancelled; nothing was changed".to_string())?;
                    // Its own task, so a new `join` aborting this one never
                    // stops it between making the Library and filling `slot`.
                    let found = tokio::spawn(async move {
                        let mut slot = slot.lock().await;
                        let aside = match (old, slot.as_ref()) {
                            (None, None) => None,
                            // A sync may have brought the approval meanwhile.
                            (Some(old), Some(library))
                                if library.device == old
                                    && !stopped
                                    && !library.never_approved()? =>
                            {
                                return Err("this Device was approved in its Library \
                                            meanwhile; nothing was changed"
                                    .into());
                            }
                            (Some(old), Some(library)) if library.device == old => {
                                Some(set_aside(&home, &mut slot).await?)
                            }
                            _ => {
                                return Err(
                                    "this Device made a Library of its own meanwhile".into()
                                );
                            }
                        };
                        let joined =
                            Library::join(&home, handed.library_key, device_key, handed.by).await;
                        match joined {
                            Ok(library) => {
                                let links = slot.insert(library).links.clone();
                                library_set.notify_one();
                                Ok((links, aside))
                            }
                            Err(e) => {
                                if let Some(aside) = aside {
                                    *slot = bring_back(&home, &aside).await;
                                }
                                Err(e)
                            }
                        }
                    });
                    found.await.map_err(|e| e.to_string())?
                })
                .await?;
            // Kept before `fri join` returns, so this Device, restarted
            // from then on, still reaches the Device asked, which may never
            // have heard where this one is.
            links.learn(&to);
            // Never told it was approved: a sync round says whether it was,
            // and a Library the other Device refused is put aside, so the
            // user can join again. One that cannot be reached to say is
            // kept: it may well have approved this one, and `fri status`
            // shows it as not synced yet, then why, until it answers.
            let approved = match heard {
                true => Ok(true),
                false => links.approved_by(to.clone()).await,
            };
            if approved == Ok(true)
                && let Err(e) = library::confirm_approved(&home_again)
            {
                eprintln!("fridrive-agent: {e}");
            }
            if let Err(e) = &approved {
                eprintln!(
                    "fridrive-agent: joined, but cannot yet learn whether the other Device \
                     approved this one: {e}"
                );
            }
            if approved == Ok(false) {
                drop(links);
                let why = "the other Device did not approve this one";
                // Its own task, like making the Library.
                let undone = tokio::spawn(async move {
                    let mut slot = slot_again.lock().await;
                    if slot.as_ref().is_some_and(|l| l.device == new) {
                        set_aside(&home_again, &mut slot).await?;
                    }
                    // Not over a Library a later join made meanwhile: the
                    // one replaced then stays put aside.
                    if let Some(aside) = aside
                        && slot.is_none()
                    {
                        *slot = bring_back(&home_again, &aside).await;
                    }
                    Ok::<(), String>(())
                });
                undone.await.map_err(|e| e.to_string())??;
                return Err(format!(
                    "{why}; the Library made for it was put aside. Join again with a new \
                     invite from that Device"
                )
                .into());
            }
            // This Device takes the Library's changes, over as many paced
            // rounds as they need, and the Device asked learns of this
            // one's own records, such as its Vault, and where to reach it.
            // `fri join` returns meanwhile; `fri status` says this Device
            // is catching up with the one asked until they are level, as
            // what it shows meanwhile may be out of date. Cut short, the
            // sync goes on at the next one from where it got to.
            tokio::spawn(async move {
                if let Err(e) = links.sync_with(to).await {
                    eprintln!("fridrive-agent: {e}");
                }
            });
            Ok::<(), link::Ended>(())
        };
        let (joins, stopped_by) = (self.joins.clone(), gate.clone());
        let waiting = tokio::spawn(async move {
            let ended = work.await.map_err(|e| match stopped_by.is_cancelled() {
                true => operations::cancelled(),
                false => join_ended(e),
            });
            joins.ended(id, ended);
        });
        *joining = Some(Joining {
            id,
            waiting,
            gate,
            takeover: false,
        });
        to_value(JoinCode {
            code,
            replaces: replaces.map(|d| d.to_string()),
            recovered: false,
        })
    }

    /// When this Device holds a recovered Library whose takeover waits for
    /// its code, or whose code was typed back while a Device it took as
    /// lost may still run (#153): asks the Device that gave `ticket` to
    /// approve this one with that code, as it approves a join, naming the
    /// Stores waiting, or once typed back those taken over. Returns the code, with the task
    /// that waits for the approval and then takes the Stores over (ADR
    /// 0023). `None` on any other Device.
    ///
    /// When the takeover cannot be read (#225), its code and Stores are not
    /// known, so it asks with a new code, for none of the Stores waiting.
    /// So it does with no takeover at all, as after a recovery from disks
    /// alone, when the Device asked does not count this one approved and no
    /// sync will tell it (#249).
    ///
    /// The Stores this Device reaches already are named each time: the
    /// Device asked gives up those it reaches too, and shows its user which.
    async fn ask_approval(
        &self,
        ticket: &str,
        keep: Option<u64>,
    ) -> Result<Option<AskedApproval>, RpcError> {
        let (links, pending, mut stores, library_key, device) = {
            let library = self.library.lock().await;
            let Some(library) = library.as_ref() else {
                return Ok(None);
            };
            // A Device that stopped, or was never approved, joins again
            // in its own place (ADR 0010), whatever its takeover kept.
            if library.stopped().map_err(internal)?.is_some()
                || library.never_approved().map_err(internal)?
            {
                return Ok(None);
            }
            let pending = match library.pending_takeover() {
                Ok(Some(pending)) => pending,
                Ok(None) if !apart_from_asked(library, ticket)? => return Ok(None),
                Ok(None) | Err(_) => takeover::Pending::new(&[], &[]).map_err(internal)?,
            };
            let reached = library.reached().map_err(internal)?;
            let links = library.links.clone();
            (links, pending, reached, library.library_key, library.device)
        };
        // A wait for that Device's approval still runs, its request held
        // there: approving that one takes the Stores over.
        if let Ok(to) = link::ticket_addr(ticket) {
            let to = DeviceId(*to.id.as_bytes());
            let asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(code) = asked.get(&to).cloned() {
                return Err(rpc_error(
                    RpcError::JOIN_FAILED,
                    Reason::AlreadyAsked,
                    "this Device already asked that one to approve it, and the request \
                     still waits there, or was just approved; approve it there",
                )
                .device(to)
                .next(Next::Approve { code }));
            }
        }
        let to = link::ticket_addr(ticket).map_err(join_failed)?;
        // Not the wait `join` puts back if this request fails.
        self.joins.clear(keep);
        let id = self.joins.asked(DeviceId(*to.id.as_bytes()), None, true);
        let _gone = self.joins.guard(id, operations::cancelled());
        for (waiting, _) in pending.stores() {
            if !stores.contains(&waiting) {
                stores.push(waiting);
            }
        }
        let asked = match (links.ask_approval(ticket, &pending.code, &stores, &library_key)).await {
            Ok(asked) => asked,
            Err(why) => {
                let error = join_failed(why);
                self.joins.ended(id, Err(error.clone()));
                return Err(error);
            }
        };
        self.joins.waiting(id, &pending.shown());
        self.joins.clear(Some(id));
        let slot = self.library.clone();
        // Never stopped: the Device asked acts on its approval (it gives
        // up the Stores it reached) before this one hears of it, so a
        // cancel here could not say nothing was changed.
        let gate = operations::Gate::new();
        let _ = gate.commit();
        let by = DeviceId(*asked.to.id.as_bytes());
        self.asked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(by, pending.shown());
        let held = Asked(self.asked.clone(), by);
        let code = pending.shown();
        let work = async move {
            let _held = held;
            let to = asked.to.clone();
            // The word may be lost after the approval: a sync tells. Said
            // here too, as no client may be waiting any more.
            if let Err(why) = asked.approved().await
                && links.approved_by(to.clone()).await != Ok(true)
            {
                eprintln!("fridrive-agent: not approved by Device {by} for the takeover: {why}");
                return Err(why);
            }
            links.approved_now(by);
            {
                let not_done = |e: String| {
                    eprintln!("fridrive-agent: takeover not done: {e}");
                    link::Ended::Failed(e)
                };
                let slot = slot.lock().await;
                let library = (slot.as_ref())
                    .filter(|l| l.device == device)
                    .ok_or_else(|| not_done("this Device's Library changed meanwhile".into()))?;
                let confirm = Confirm::ApprovedBy {
                    by,
                    asked: &pending,
                };
                (library.take_over(confirm).await).map_err(not_done)?;
            }
            tokio::spawn(async move {
                if let Err(e) = links.sync_with(to).await {
                    eprintln!("fridrive-agent: {e}");
                }
            });
            Ok(())
        };
        let joins = self.joins.clone();
        let waiting = tokio::spawn(async move {
            joins.ended(id, work.await.map_err(join_ended));
        });
        Ok(Some(AskedApproval {
            code,
            waiting: Joining {
                id,
                waiting,
                gate,
                takeover: true,
            },
        }))
    }

    /// `op` stops by the gate of the request to join `j` from now on,
    /// while that waits, and no longer stops once it ended. One cancelled whose request a new `join` replaced
    /// since `settle` handed `op` to it ends `op` as cancelled, as said.
    fn hand_over(&self, j: &Joining, op: &Op) -> Result<(), RpcError> {
        if let Some(before) = op.gate.handed()
            && !Arc::ptr_eq(&before, &j.gate)
            && before.is_cancelled()
        {
            return Err(operations::cancelled());
        }
        if self.joins.outcome(j.id).is_none() {
            op.gate.hand_to(j.gate.clone());
        } else if op.gate.handed().is_some() {
            // Ended already, so `op` ends at once with how: a cancel no
            // longer goes to the request it followed before.
            let ended = operations::Gate::new();
            let _ = ended.commit();
            op.gate.hand_to(ended);
        }
        Ok(())
    }

    /// Settles, before `start` replies, what a cancel of the operation
    /// `op` started as `method` says, so one sent at once is answered
    /// truly (#195). Never waits, so the connection reads on: while a
    /// `join` is under way `join_finish` does not stop, until it follows
    /// the request that `join` makes. With no request out, or one ended,
    /// it ends at once, and does not stop either.
    fn settle(&self, method: &str, op: &Op) {
        if method != method::JOIN_FINISH {
            return;
        }
        let _ = op.gate.commit();
        if let Ok(joining) = self.joining.try_lock()
            && let Some(j) = joining.as_ref()
        {
            let _ = self.hand_over(j, op);
        }
    }

    /// Waits for the request `join` made last to be approved and the
    /// Library to be on this Device, or the takeover done; once it ended,
    /// says how again, so a client that went away meanwhile learns it.
    /// Several may wait on it.
    /// A cancel stops it while the Device asked has yet to hand this one
    /// the Library: the request to join is dropped, as when `join` asks
    /// again, and nothing is made. Once the Library is being made here it
    /// goes on.
    async fn join_finish(&self, op: &Op) -> Result<Value, RpcError> {
        wait_for_test("FRIDRIVE_TEST_JOIN_FINISH_WAIT_FILE").await;
        let (id, gate, waiting) = match self.joining.lock().await.as_ref() {
            Some(j) => {
                self.hand_over(j, op)?;
                (j.id, j.gate.clone(), j.waiting.abort_handle())
            }
            None => {
                return Err(rpc_error(
                    RpcError::JOIN_FAILED,
                    Reason::NoJoinRequestOut,
                    "no request to join is out",
                )
                .next(Next::Join {
                    through: Vec::new(),
                }));
            }
        };
        let mut changed = self.joins.changes();
        if self.joins.outcome(id).is_none() {
            op.tell(Step::WaitingForApproval, None, None);
        }
        loop {
            if let Some(outcome) = self.joins.outcome(id) {
                return outcome.map(|()| Value::Null);
            }
            if !self.joins.listed(id) {
                return Err(join_failed("a new request to join took its place".into()));
            }
            tokio::select! {
                _ = changed.changed() => {}
                () = gate.cancelled() => {
                    waiting.abort();
                    self.joins.ended(id, Err(operations::cancelled()));
                }
            }
        }
    }

    /// Turns away the Device asking to join named by its whole key.
    async fn refuse(&self, params: Value) -> Result<Value, RpcError> {
        let Refuse { device, request } = parse(params)?;
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        match library.links.refuse(&device, request.as_deref()) {
            true => Ok(Value::Null),
            false => Err(rpc_error(
                RpcError::NOT_FOUND,
                Reason::NoSuchJoinRequest,
                "no Device with this key is asking to join",
            )),
        }
    }

    async fn approve(&self, params: Value) -> Result<Value, RpcError> {
        let Approve {
            code,
            replacing,
            seen,
            request,
        } = parse(params)?;
        // Why this Device's own takeover cannot be read, if so: the code may
        // still be a joining Device's, which needs none of it (#225).
        let mut unreadable = None;
        if seen.is_some() {
            let asked_with = |a: &link::Asking| {
                link::digits(&a.code) == link::digits(&code)
                    && request.as_ref().is_none_or(|id| a.id == *id)
            };
            // One no longer asking is refused below.
            if let Some(asking) = self.asking(asked_with).await? {
                self.judged(false, |this, view, uncounted| {
                    let cost = cost_of_joining(view, this, &asking, uncounted)?;
                    at_most_as_seen(&seen, &cost)?;
                    Ok((Vec::new(), ()))
                })
                .await?;
            }
        }
        // Not held while the joining Device takes the Library.
        let links = match self.library.lock().await.as_ref() {
            // The code of this recovered Device's own takeover, typed back
            // here as no other Device runs to approve it (ADR 0023).
            Some(library) if replacing.is_none() && request.is_none() => {
                match library.pending_takeover() {
                    Ok(pending) => {
                        if let Some(taken_over) = library
                            .take_over(Confirm::Typed(&code))
                            .await
                            .map_err(internal)?
                        {
                            return to_value(Approved {
                                device: library.device.to_string(),
                                replaced: None,
                                cost: None,
                                taken_over: taken_over.stores,
                                taken_over_stores: taken_over.waiting,
                                confirmed: true,
                                gives_up: Vec::new(),
                                gives_up_stores: Vec::new(),
                            });
                        }
                        if pending.is_some_and(|p| p.typed && p.matches(&code)) {
                            return Err(rpc_error(
                                RpcError::JOIN_FAILED,
                                Reason::AlreadyTypedBack,
                                "this code was already typed back here, so recovery is \
                                 confirmed; a Device of this Library still running approves \
                                 this one with it when this one asks it to join",
                            )
                            .next(Next::Join {
                                through: Vec::new(),
                            }));
                        }
                    }
                    Err(why) => unreadable = Some(why),
                }
                (
                    library.links.clone(),
                    library.catalog.clone(),
                    library.device,
                )
            }
            Some(library) => (
                library.links.clone(),
                library.catalog.clone(),
                library.device,
            ),
            None => return Err(no_library()),
        };
        let (links, catalog, this) = links;
        // Read before approving: the Device approved may sync at once, and
        // this one then reaches the Stores it gave up no more.
        let stores = catalog.read(Stores).map_err(internal)?;
        match links
            .approve(&code, replacing.as_deref(), request.as_deref())
            .await
        {
            Ok(approved) => {
                // A recovered Device takes over the Stores it asked for
                // that this Device reaches: said, so the user sees it.
                let gives_up = given_up(&stores, &approved.stores, this);
                let mut cost = approved.cost;
                if let Some(cost) = &mut cost {
                    // Marked as `cost` marked it before, to be compared.
                    cost.seen = joining_mark(approved.device, approved.replaced, &code, cost)?;
                }
                to_value(Approved {
                    device: approved.device.to_string(),
                    replaced: approved.replaced.map(|d| d.to_string()),
                    cost,
                    taken_over: Vec::new(),
                    taken_over_stores: Vec::new(),
                    confirmed: false,
                    gives_up: (gives_up.iter()).map(|s| place_named(&s.place)).collect(),
                    gives_up_stores: gives_up,
                })
            }
            Err(link::Refusal::NotFound) => {
                let none = format!("no Device is asking to join with the code {code}");
                Err(match unreadable {
                    None => rpc_error(RpcError::NOT_FOUND, Reason::NoSuchJoinRequest, none),
                    Some(why) => rpc_error(
                        RpcError::JOIN_FAILED,
                        Reason::TakeoverUnreadable,
                        format!(
                            "{none}, and whether it is the code of this Device's own recovery \
                             cannot be told: {why}"
                        ),
                    )
                    .path(takeover::path(&self.home)),
                })
            }
            Err(link::Refusal::Failed(why)) => Err(join_failed(why)),
            Err(link::Refusal::ReplacesNone(why)) => {
                Err(rpc_error(RpcError::JOIN_FAILED, Reason::ReplacesNone, why)
                    .next(Next::Approve { code }))
            }
            Err(link::Refusal::Replacing { why, old }) => {
                Err(
                    rpc_error(RpcError::JOIN_FAILED, Reason::ReplacesDevice, why)
                        .device(old)
                        .next(Next::ApproveReplacing {
                            code,
                            replacing: old.to_string(),
                        }),
                )
            }
        }
    }

    async fn files(&self, params: Value) -> Result<Value, RpcError> {
        let asked: ListFiles = parse_or_default(params)?;
        let here = self.here().await?;
        // A search may look through every File.
        let list = tokio::task::spawn_blocking(move || list_files(&here, asked))
            .await
            .map_err(internal)??;
        to_value(list)
    }

    async fn get(&self, params: Value, op: &Op) -> Result<Value, RpcError> {
        let GetFile {
            file,
            id,
            version,
            to,
        } = parse(params)?;
        // Not holding the Library while downloading, so other calls are
        // answered.
        let here = self.here().await?;
        let which = match (id, file.as_os_str().is_empty()) {
            (None, false) => {
                let held = match fridrive_protocol::resolve(&file) {
                    Ok(path) => self.folders().await?.held_at(&path).map_err(internal)?,
                    Err(_) => None,
                };
                get::Which::Path { path: file, held }
            }
            (Some(id), true) => get::Which::Id(id),
            _ => {
                return Err(invalid(
                    Reason::BadParams,
                    "give the File's path or its id, one of them",
                ));
            }
        };
        match get::get(here, which, version, to, op).await {
            Ok(got) => to_value(got),
            Err(get::GetError::Refused(error)) => Err(error),
            Err(get::GetError::Stopped) => Err(operations::cancelled()),
            Err(get::GetError::Unreachable(why)) => {
                Err(rpc_error(RpcError::UNREACHABLE, Reason::Unreachable, why))
            }
            Err(get::GetError::Failed(why)) => Err(internal(why)),
        }
    }

    /// Rebuilds the Library from its Recovery phrase and its Stores, on a
    /// Device without one. Everything is read and checked before anything
    /// is written, so a wrong phrase changes nothing, and nor does a
    /// cancel while the Stores are read; once the Library is being
    /// written it no longer stops.
    async fn recover(&self, params: Value, op: &Op) -> Result<Value, RpcError> {
        // Never echoed back, and wiped: the parameters hold the Recovery
        // phrase.
        let mut params = params;
        let parsed = Recover::deserialize(&params);
        fridrive_protocol::wipe(&mut params);
        let Recover {
            phrase,
            stores,
            proton,
        } = parsed.map_err(|_| {
            rpc_error(
                RpcError::INVALID_PARAMS,
                Reason::BadParams,
                "recover takes the phrase as a list of words and the Stores as a list of paths",
            )
        })?;
        let phrase = zeroize::Zeroizing::new(phrase);
        let failed = |why: String| rpc_error(RpcError::RECOVER_FAILED, Reason::RecoverFailed, why);
        // Held throughout, so no other Library is made meanwhile.
        let mut library = self.library.lock().await;
        // A Library that stopped with no other Device to let it join again
        // is replaced (ADR 0010).
        let replaces = match library.as_ref() {
            None => {
                Library::can_found(&self.home).map_err(failed)?;
                None
            }
            Some(old) if old.stopped().map_err(internal)?.is_some() => Some(old.device),
            Some(_) => return Err(library_exists()),
        };
        let library_key = recover::key_of(&phrase)
            .map_err(|why| rpc_error(RpcError::RECOVER_FAILED, Reason::NotAPhrase, why))?;
        let home = std::fs::canonicalize(&self.home).map_err(internal)?;
        let mut folders = Vec::new();
        for folder in stores {
            if !folder.is_absolute() {
                return Err(not_absolute(&folder));
            }
            let folder = std::fs::canonicalize(&folder).map_err(|e| {
                rpc_error(
                    RpcError::RECOVER_FAILED,
                    Reason::CannotOpen,
                    format!("cannot open {}: {e}", folder.display()),
                )
                .path(&folder)
            })?;
            if overlap(&folder, &home) {
                return Err(own_storage(&folder, &home));
            }
            folders.push(recover::Place::Disk(folder));
        }
        folders.extend(proton.into_iter().map(recover::Place::Proton));
        let id = library::library_id(&library_key).to_string();
        let total = folders.len() as u64;
        op.tell(Step::ReadingStores, Some(0), Some(total));
        let op_now = op.clone();
        let reading = tokio::task::spawn_blocking(move || {
            recover::read(&id, &library_key, &folders, &|read| {
                op_now.tell(Step::ReadingStores, Some(read), Some(total));
                !op_now.gate.is_cancelled()
            })
        });
        // Reading changes nothing: it is let go on a cancel.
        let read =
            op.gate
                .until(reading)
                .await?
                .map_err(internal)?
                .map_err(|refused| match refused {
                    recover::Refused::Stopped => operations::cancelled(),
                    recover::Refused::SignedOut(why) => {
                        rpc_error(RpcError::SIGNED_OUT, Reason::SignedOut, why)
                    }
                    recover::Refused::Failed(why) => failed(why),
                })?;
        op.gate.commit()?;
        op.tell(Step::MakingLibrary, None, None);
        let aside = match replaces {
            Some(_) => Some(set_aside(&self.home, &mut library).await.map_err(failed)?),
            None => None,
        };
        let recovered =
            Library::recover(&self.home, library_key, read.ops, read.stores, replaces).await;
        let (recovered, notes) = match recovered {
            Ok(recovered) => recovered,
            Err(e) => {
                if let Some(aside) = aside {
                    *library = bring_back(&self.home, &aside).await;
                }
                return Err(failed(e));
            }
        };
        // In the slot first, so the running Library is never dropped.
        let recovered = library.insert(recovered);
        self.library_set.notify_one();
        let summary = recovered.catalog.read(Summary).map_err(internal)?;
        to_value(Recovered {
            files: summary.files,
            versions: summary.versions,
            warnings: (read.warnings.iter().chain(&notes.left_out))
                .map(|w| w.what.clone())
                .collect(),
            left_out: read.warnings.into_iter().chain(notes.left_out).collect(),
            takeover: notes.takeover,
        })
    }

    async fn devices(&self) -> Result<Value, RpcError> {
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        to_value(DeviceList {
            devices: device_entries(library).map_err(internal)?,
            // Taken with the Library held, as `status` takes it.
            events_seq: self.events_seq.load(Ordering::SeqCst),
            events_run: self.events_run.clone(),
        })
    }

    /// Has `work` judge a step nothing undoes, or say what one costs, by the
    /// Copies left without those this Device has cause to think are not there
    /// or not whole; and records the Facts it gives, in that very write, if
    /// `records`. What is damaged is read before the Library is held for it,
    /// and again when another pack was found so since, `TRIES` times at most.
    /// `work` runs with the Catalog held.
    async fn judged<T>(
        &self,
        records: bool,
        work: impl Fn(DeviceId, &View, &Uncounted) -> Result<(Vec<Fact>, T), RpcError>,
    ) -> Result<T, RpcError> {
        let mut tries = 0;
        loop {
            tries += 1;
            let reading = match self.library.lock().await.as_ref() {
                Some(library) => library.doubtful(),
                None => return Err(no_library()),
            };
            let doubtful = reading.await.map_err(internal)?;
            wait_for_test("FRIDRIVE_TEST_JUDGE_WAIT_FILE").await;
            let library = self.library.lock().await;
            let library = library.as_ref().ok_or_else(no_library)?;
            let last = tries == TRIES;
            let work = |view: &View| match doubtful.uncounted(view, last).map_err(internal)? {
                Some(uncounted) => {
                    work(library.device, view, &uncounted).map(|(facts, done)| (facts, Some(done)))
                }
                None => Ok((Vec::new(), None)),
            };
            let done = match records {
                true => decide(&library.catalog, work).await?,
                false => library.catalog.look(work)?.1,
            };
            if let Some(done) = done {
                return Ok(done);
            }
        }
    }

    /// The request to join that `is` picks, if it still waits.
    async fn asking(
        &self,
        is: impl Fn(&link::Asking) -> bool,
    ) -> Result<Option<link::Asking>, RpcError> {
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        Ok((library.links.asking_to_join().into_iter()).find(is))
    }

    /// Removes the Device named by its key or the start of it, at least
    /// `REMOVAL_START` characters long, as nothing undoes it (#223).
    async fn remove_device(&self, params: Value) -> Result<Value, RpcError> {
        let RemoveDevice { device, seen } = parse(params)?;
        let remove = |this, view: &View, uncounted: &Uncounted| {
            let removed = removable(view, this, &device)?;
            let cost = cost_of_device(view, removed, uncounted)?;
            at_most_as_seen(&seen, &cost)?;
            let facts = library::removal(view, removed).map_err(internal)?;
            Ok((facts, removed))
        };
        let removed = self.judged(true, remove).await?;
        to_value(DeviceRemoved {
            device: removed.to_string(),
        })
    }

    /// Names the Device named by its key or the start of it anew.
    async fn rename_device(&self, params: Value) -> Result<Value, RpcError> {
        let RenameDevice { device, name } = parse(params)?;
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        let device = (library.catalog).look(|view| named_device(view, &device))?;
        let name = name.trim().to_owned();
        if let Err(why) = fridrive_catalog::device_name(&name) {
            return Err(invalid(Reason::BadName, why));
        }
        let fact = Fact::DeviceNamed { device, name };
        (library.catalog.record(Origin::User, vec![fact]).await).map_err(internal)?;
        let entry = (device_entries(library).map_err(internal)?.into_iter())
            .find(|e| e.device == device.to_string())
            // Removed meanwhile by a sync: as if it was never there.
            .ok_or_else(|| no_such_device(&device.to_string()))?;
        to_value(entry)
    }

    /// Retires the Store named as `status` shows it, or by the start of
    /// its id (ADR 0024).
    async fn remove_store(&self, params: Value) -> Result<Value, RpcError> {
        let RemoveStore {
            store: named,
            lost,
            seen,
        } = parse(params)?;
        let folder = as_recorded(&named);
        let retire = |_, view: &View, uncounted: &Uncounted| {
            let (id, place, device) = removable_store(view, &named, &folder)?;
            let cost = cost_of_store(view, id, uncounted)?;
            at_most_as_seen(&seen, &cost)?;
            if cost.versions_lost > 0 && !lost {
                let versions_lost = cost.versions_lost;
                let removed = view.read(Removed).map_err(internal)?.contains(&device);
                let why = if removed {
                    let name = view.read(DeviceName(device)).map_err(internal)?;
                    let name = name.unwrap_or_else(|| device.to_string()[..8].to_owned());
                    format!(
                        "{versions_lost} Versions have their only Copy in {}, which Device \
                         {name} reached before it was removed. To keep them, add it on a Device \
                         it is connected to",
                        place_named(&place)
                    )
                } else {
                    format!(
                        "{versions_lost} Versions have their only Copy in {named}; retiring \
                         it loses them. Connect it to keep them, or if it is gone for good, \
                         retire it anyway, losing them"
                    )
                };
                let refused = invalid(Reason::OnlyCopies, why);
                let refused = match removed {
                    true => refused.device(device),
                    false => refused,
                };
                return Err(refused.store(id).versions(versions_lost).next(
                    Next::RemoveStoreLost {
                        store: id.to_string(),
                    },
                ));
            }
            let removed = StoreRemoved {
                store: place,
                copies_lost: cost.copies,
                versions_lost: cost.versions_lost,
            };
            Ok((vec![Fact::StoreRetired { store: id }], removed))
        };
        let removed = self.judged(true, retire).await?;
        to_value(removed)
    }

    /// What a step costs that nothing undoes, for the person to see before
    /// they decide on it; the step itself takes `Cost::seen` back.
    async fn cost(&self, params: Value) -> Result<Value, RpcError> {
        let of: CostOf = parse(params)?;
        let folder = match &of {
            CostOf::Store(store) => as_recorded(store),
            _ => PathBuf::new(),
        };
        let asking = match &of {
            CostOf::Joining(request) => {
                let asking = self.asking(|a| a.id == *request).await?;
                Some(asking.ok_or_else(|| {
                    rpc_error(
                        RpcError::NOT_FOUND,
                        Reason::NoSuchJoinRequest,
                        "no such request to join is waiting",
                    )
                })?)
            }
            _ => None,
        };
        let cost = |this, view: &View, uncounted: &Uncounted| {
            let cost = match (&of, &asking) {
                (CostOf::Device(device), _) => {
                    cost_of_device(view, removable(view, this, device)?, uncounted)
                }
                (CostOf::Store(store), _) => {
                    let (id, ..) = removable_store(view, store, &folder)?;
                    cost_of_store(view, id, uncounted)
                }
                (CostOf::Joining(_), asking) => {
                    let asking = asking.as_ref().expect("found above");
                    cost_of_joining(view, this, asking, uncounted)
                }
            };
            Ok((Vec::new(), cost?))
        };
        let cost = self.judged(false, cost).await?;
        to_value(cost)
    }

    async fn review(&self, params: Value) -> Result<Value, RpcError> {
        let ReviewPage { after, limit } = parse_or_default(params)?;
        let take = pages::Take::asked(after.is_some(), limit)?;
        // Paged by when each was found, then by id: an answered question
        // leaves the queue, so only where it stood in that order, not the
        // question itself, can mark where a page ends.
        let after = match &after {
            None => None,
            Some(after) => {
                let (ms, id) = after.split_once('.').ok_or_else(pages::bad_cursor)?;
                let ms = ms.parse::<u64>().map_err(|_| pages::bad_cursor())?;
                id.parse::<FileId>().map_err(|_| pages::bad_cursor())?;
                Some((ms, id.to_owned()))
            }
        };
        let library = self.library.lock().await;
        let catalog = &library.as_ref().ok_or_else(no_library)?.catalog;
        let mut queue: Vec<_> = (catalog.read(ReviewQueue).map_err(internal)?.into_iter())
            .map(|q| (q.asked_ms, q.file.to_string(), q))
            .filter(|(ms, id, _)| {
                after
                    .as_ref()
                    .is_none_or(|after| (*ms, id) > (after.0, &after.1))
            })
            .collect();
        // The whole queue is read and sorted for every page, as it is small;
        // paging bounds the reply, and the Versions read for the page alone.
        queue.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let page = pages::take(
            take,
            queue,
            |(_, _, q)| {
                let outlook = catalog.read(OutlookOf(&q)).map_err(internal)?;
                same_path(&q, outlook)
            },
            |q| format!("{}.{}", q.asked_ms, q.id),
        )?;
        to_value(Review {
            questions: page.items,
            next: page.next,
        })
    }

    /// Answers the question whose id starts with the digits given.
    async fn answer(&self, params: Value) -> Result<Value, RpcError> {
        let AnswerQuestion {
            id,
            answer,
            seen: shown,
        } = parse(params)?;
        let library = self.library.lock().await;
        let catalog = &library.as_ref().ok_or_else(no_library)?.catalog;
        let start = id.trim().to_lowercase();
        let questions = catalog.read(ReviewQueue).map_err(internal)?;
        let matching: Vec<_> = (questions.into_iter())
            .filter(|q| !start.is_empty() && q.file.to_string().starts_with(&start))
            .collect();
        let question = match &matching[..] {
            [] => return Err(no_such_question(&id)),
            [one] => one,
            _ => {
                return Err(invalid(
                    Reason::Ambiguous,
                    format!("more than one question starts with {id:?}; give more of it"),
                )
                .candidates(matching.iter().map(|q| q.file.to_string()).collect()));
            }
        };
        let file = question.file;
        let answer = match answer {
            SamePathAnswer::SameFile => Answer::SameFile,
            SamePathAnswer::DifferentFiles => Answer::DifferentFiles,
        };
        let outlook = catalog.read(OutlookOf(question)).map_err(internal)?;
        let seen = same_path(question, outlook.clone())?.seen;
        wait_for_test("FRIDRIVE_TEST_ANSWER_WAIT_FILE").await;
        // What a scan or a sync changes after this is caught in the write.
        if shown.is_some_and(|shown| shown != seen)
            || !(catalog.answer(question.clone(), outlook, answer).await).map_err(internal)?
        {
            let waits = catalog.read(ReviewQueue).map_err(internal)?;
            if !waits.iter().any(|q| q.file == file) {
                return Err(no_such_question(&id));
            }
            return Err(rpc_error(
                RpcError::BUSY,
                Reason::ChangedSince,
                "one of the two Files changed since; nothing was answered",
            ));
        }
        let path = catalog
            .read(Get(file))
            .map_err(internal)?
            .and_then(|record| record.path)
            .ok_or_else(|| internal("the File answered about is at no path"))?;
        let file = catalog.read(Joined(file)).map_err(internal)?.to_string();
        to_value(Answered { path, file })
    }

    async fn here(&self) -> Result<get::Here, RpcError> {
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        Ok(get::Here {
            catalog: library.catalog.clone(),
            links: library.links.clone(),
            vault: library.vault.clone(),
            vault_store: library.vault_store,
            downloads: library.downloads.clone(),
            device: library.device,
            library: library.id.clone(),
            library_key: library.library_key,
        })
    }

    async fn folders(&self) -> Result<Folders, RpcError> {
        match self.library.lock().await.as_ref() {
            Some(library) => Ok(library.folders.clone()),
            None => Err(no_library()),
        }
    }

    /// Confirms the Recovery phrase once the words typed back are those at
    /// the positions the last `init` asked for (ADR 0026, point 11).
    async fn confirm_phrase(&self, params: Value) -> Result<Value, RpcError> {
        // Wiped: the parameters hold words of the Recovery phrase.
        let mut params = params;
        let parsed = match params {
            Value::Null => Ok(ConfirmPhrase::default()),
            _ => ConfirmPhrase::deserialize(&params),
        };
        fridrive_protocol::wipe(&mut params);
        let given = parsed.map_err(|_| {
            invalid(
                Reason::BadParams,
                "confirm_phrase takes the words asked back as a list of positions and words",
            )
        })?;
        let library = self.library.lock().await;
        let library = library.as_ref().ok_or_else(no_library)?;
        if !given.words.is_empty() {
            // Once confirmed, the phrase is never read again.
            if let Some(phrase) = library.unseen_phrase().map_err(internal)? {
                let mut asked = self.phrase_check.lock().unwrap_or_else(|e| e.into_inner());
                // None asked in this run, as when the Agent restarted
                // since `init`: these are asked now, as `wrong_words`.
                if asked.is_empty() {
                    *asked = phrase_check::pick(phrase.len()).map_err(internal)?;
                }
                let wrong = phrase_check::wrong(&phrase, &asked, &given.words);
                if !wrong.is_empty() {
                    return Err(invalid(
                        Reason::WrongWords,
                        "the words typed back are not those of the Recovery phrase \
                         at the positions asked; it is not confirmed",
                    )
                    .positions(wrong));
                }
            }
        }
        library.confirm_phrase().map_err(internal)?;
        Ok(Value::Null)
    }
}

/// Closes the Library in `slot`, whose Device stopped and is being
/// replaced, and moves its Catalog and keys aside; returns where. On
/// failure it stays in `slot`.
async fn set_aside(home: &Path, slot: &mut Option<Library>) -> Result<PathBuf, String> {
    let library = slot.as_ref().expect("a Library to set aside");
    library.close().await?;
    let device = library.device;
    drop(slot.take());
    library::put_aside(home, device)
}

/// Puts back the Library `set_aside` moved to `aside`, when the one
/// replacing it could not be made, and opens it again.
async fn bring_back(home: &Path, aside: &Path) -> Option<Library> {
    if let Err(e) = library::put_back(home, aside) {
        eprintln!(
            "fridrive-agent: {e}; the old Library is in {}",
            aside.display()
        );
        return None;
    }
    match Library::open(home).await {
        Ok(library) => library,
        Err(e) => {
            eprintln!("fridrive-agent: cannot open the Library put back: {e}");
            None
        }
    }
}

/// The Device that reaches the Store `marked`, when this Library records
/// it and that is not `device`: one place is one Store (ADR 0022 P3).
fn reached_elsewhere(
    stores: &[StoreRecord],
    marked: Option<StoreId>,
    device: DeviceId,
) -> Option<DeviceId> {
    let store = stores.iter().find(|s| Some(s.store) == marked)?;
    (store.kind.device() != device).then(|| store.kind.device())
}

/// A new Store's id, which says the Device `device` minted it, so that a
/// Device finding the Store's marker before the Store's record knows
/// whether the marker is its own, left when it stopped before recording the
/// Store, or another Device's (#128). It is a version 8 UUID: 60 bits of the
/// Device's hash, then 62 random bits. A Store id minted before is a random
/// version 4 UUID, which says nothing of its Device. The marker keeps its
/// form, so every Agent reads it as before.
fn mint_store(device: DeviceId) -> StoreId {
    let mut id = StoreId::new().0;
    let hash = blake3::derive_key("fridrive 2026 store minted by", &device.0);
    id[..8].copy_from_slice(&hash[..8]);
    id[6] = 0x80 | (hash[6] & 0x0f);
    id[8] = 0x80 | (id[8] & 0x3f);
    StoreId(id)
}

/// Refuses, as not yet, to take up the unrecorded marker of the Store
/// `store` at `place` for this Device `device` when another current Device
/// of `devices` minted it: that Device recorded the Store, or will when it
/// adds the place again, and its record has not reached this one. A marker
/// minted by this Device, by a Device removed or replaced (ADR 0010), by no
/// Device known here, or before Store ids said their Device, is taken up,
/// so no place is lost for good to a Device that is gone.
fn minted_by_another(
    store: StoreId,
    device: DeviceId,
    devices: &[DeviceId],
    place: &str,
) -> Result<(), RpcError> {
    let version_8 = store.0[6] >> 4 == 8 && store.0[8] >> 6 == 0b10;
    let minter = devices
        .iter()
        .find(|d| version_8 && mint_store(**d).0[..8] == store.0[..8]);
    match minter {
        Some(minter) if *minter != device => Err(rpc_error(
            RpcError::BUSY,
            Reason::StoreNotHereYet,
            format!(
                "{place} is already a Store of this Library, added by Device {minter}, \
                 whose record of it has not reached this Device yet; its Copies count \
                 once. Try again once that Device has synced with this one; if it is \
                 gone for good, remove that Device and add the place again"
            ),
        )
        .store(store)
        .device(minter)
        .next(Next::RemoveDevice {
            device: minter.to_string(),
        })),
        _ => Ok(()),
    }
}

/// The Alerts for this Device's Stores it has not reached for long: each
/// is to be retired on a date, or kept as it holds the only Copy of some
/// Version (see `retire`).
fn retiring_alerts(
    this: DeviceId,
    stores: &[StoreRecord],
    doing: &StoresHealth,
    now_ms: u64,
) -> Vec<Alert> {
    let retiring = retire::Retiring::from_env();
    let shown = shown_time;
    let mut alerts = Vec::new();
    for s in stores.iter().filter(|s| s.kind.device() == this) {
        let name = match &s.kind {
            StoreKind::Vault { .. } => continue,
            StoreKind::LocalDisk { path, .. } => path.display().to_string(),
            StoreKind::Proton { folder, .. } => folder.clone(),
        };
        let Some(since) = doing.unseen_since(s.store) else {
            continue;
        };
        let retire_ms = match retiring.due(Some(since), doing.noticed(s.store), now_ms) {
            None => continue,
            Some(retire::Due::Warn { retire_ms }) => retire_ms,
            Some(retire::Due::Retire) => {
                let only = doing.only_copies(s.store);
                // Retired at the Mover's next look: still warned of until
                // then, so the Alert ends once it is retired, not before.
                if only == 0 {
                    now_ms
                } else {
                    alerts.push(Alert {
                        id: format!("store_unreached:{}", s.store),
                        kind: AlertKind::StoreUnreached,
                        what: format!("{name} has not been reached since {}", shown(since)),
                        since_ms: since,
                        why: format!(
                            "It holds the only Copy of {only} Versions, so it is not \
                                 retired on its own. Connect it to keep them; if it is gone \
                                 for good, they are lost with it"
                        ),
                        store: Some(s.store.to_string()),
                        data: AlertData {
                            only_copies: Some(only),
                            ..AlertData::default()
                        },
                    });
                    continue;
                }
            }
        };
        let alert = Alert {
            id: format!("store_retiring:{}", s.store),
            kind: AlertKind::StoreRetiring,
            what: format!(
                "{name} will be retired on {} at the earliest",
                shown(retire_ms)
            ),
            since_ms: since,
            why: format!(
                "This Device has not reached it since {}. The notice counts only while \
                 FriDrive runs, so it is later if this Device is off. Once retired, its \
                 Copies no longer count, and those the Rule needs are made again in other \
                 Stores. Connect it before then to keep it; if it is gone for good, it can \
                 be retired now",
                shown(since)
            ),
            store: Some(s.store.to_string()),
            data: AlertData {
                retire_ms: Some(retire_ms),
                ..AlertData::default()
            },
        };
        alerts.push(alert);
    }
    alerts
}

/// Where `problem` stands in the list of what is wrong, whatever else is in
/// it: its group, the Device or path it is about, and its kind. Of the
/// folders' problems there can be thousands and `status` lists only the first
/// few, so the others, which are few, come before them, and the files that
/// only keep changing, which settle by themselves, after all else: what is not
/// listed is then never worse than all that is.
fn place(problem: &Problem) -> (u8, &Path, u8) {
    let (group, kind) = match problem.kind {
        ProblemKind::TakeoverUnreadable => (0, 0),
        ProblemKind::RemovedBy => (1, 0),
        ProblemKind::NotApprovedBy => (1, 1),
        ProblemKind::WatcherStopped => (2, 0),
        ProblemKind::FolderMissing => (3, 0),
        ProblemKind::CannotWatch => (3, 1),
        ProblemKind::CannotList => (3, 2),
        ProblemKind::CannotRecord => (3, 3),
        ProblemKind::Other => (4, 0),
        ProblemKind::KeepsChanging => (5, 0),
    };
    let about = match (&problem.device, &problem.path) {
        (Some(device), _) => Path::new(device),
        (None, Some(path)) => path,
        (None, None) => Path::new(""),
    };
    (group, about, kind)
}

/// `place` as a cursor, which marks the place also once the problem is gone.
fn problem_cursor(problem: &Problem) -> String {
    let (group, about, kind) = place(problem);
    pages::bytes_cursor(&[&[group], about.as_os_str().as_bytes(), &[kind]].concat())
}

/// No question waiting starts with `id`, or none does any more.
fn no_such_question(id: &str) -> RpcError {
    rpc_error(
        RpcError::NOT_FOUND,
        Reason::NoSuchQuestion,
        format!("no question waiting in the Review queue starts with {id:?}"),
    )
}

/// The question `q` as `review` gives it, `outlook` being what its answers
/// would do.
fn same_path(q: &Question, outlook: Outlook) -> Result<SamePath, RpcError> {
    let newest = |newest: Option<fridrive_catalog::Newest>, trashed| Newest {
        version: newest.map_or_else(String::new, |v| v.version.to_string()),
        size: newest.map_or(0, |v| v.size),
        modified_ms: newest.map_or(0, |v| v.modified_ms),
        trashed,
    };
    let mut question = SamePath {
        id: q.file.to_string(),
        device: q.device.to_string(),
        asked_ms: q.asked_ms,
        found: newest(outlook.found, outlook.found_trashed),
        there_first: newest(outlook.there_first, outlook.there_first_trashed),
        there_first_file: q.beside.to_string(),
        on_top: outlook.on_top.map_or_else(String::new, |v| v.to_string()),
        path: outlook.path.unwrap_or_else(|| q.path.clone()),
        there_first_path: outlook.there_first_path,
        apart: outlook.apart,
        seen: String::new(),
    };
    question.seen = mark(&question)?;
    Ok(question)
}

/// Stands for all that `said` says, field by field as a client reads it, for
/// the client to hand back with what the person decides on it.
fn mark(said: &impl serde::Serialize) -> Result<String, RpcError> {
    let said = serde_json::to_vec(said).map_err(internal)?;
    Ok(blake3::hash(&said).to_string())
}

/// The watched folder `folder`, with how many of `files`, all the Library's,
/// are in it.
fn watched(folders: &Folders, files: &[fridrive_catalog::Listed], folder: PathBuf) -> Watched {
    Watched {
        files: files.iter().filter(|f| f.path.starts_with(&folder)).count() as u64,
        skipped: folders.skipped_count(Some(&folder)),
        missing: folders.is_missing(&folder),
        folder,
    }
}

/// Where `file`, of which the Catalog holds `record`, is on this Device's
/// disk, if a watched folder holds it (`FileVersions::on_disk`).
fn on_disk(
    folders: &Folders,
    catalog: &fridrive_catalog::Catalog,
    file: FileId,
    record: &fridrive_catalog::FileRecord,
) -> Result<Option<PathBuf>, RpcError> {
    if record.trashed_ms.is_some() {
        return Ok(None);
    }
    // By the path first: a File that joined another is still seen as itself.
    let held = match &record.path {
        Some(path) => folders.held_at(path).map_err(internal)?,
        None => None,
    };
    let there = match held {
        Some(held) => catalog.read(Joined(held)).map_err(internal)? == file,
        None => false,
    };
    let path = match there {
        true => record.path.clone(),
        false => folders.path_of(file).map_err(internal)?,
    };
    // One in a folder no longer watched is still noted where it was.
    Ok(path.filter(|p| {
        folders.added().iter().any(|folder| p.starts_with(folder))
            && std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
    }))
}

/// Why `place`, which held a Store this Library retired, is not a Store
/// again as it is (ADR 0024).
fn retired_place(place: &str, store: StoreId) -> RpcError {
    invalid(
        Reason::RetiredStore,
        format!(
            "{place} was a Store of this Library, retired since, so its Copies no longer \
             count. To keep Copies there again, delete the file fridrive-store in it and add \
             it again, or choose another folder"
        ),
    )
    .store(store)
}

/// The Store `store` at `place` is another current Device's, `device`.
fn already_a_store(place: &str, store: Option<StoreId>, device: DeviceId) -> RpcError {
    let error = invalid(
        Reason::StoreOfAnotherDevice,
        format!(
            "{place} is already a Store of this Library, reached by Device {device}; \
             its Copies count once"
        ),
    )
    .device(device);
    match store {
        Some(store) => error.store(store),
        None => error,
    }
}

/// The Alert that Files have had no Copy left of their newest Version since
/// `since_ms`, unless none of those `out` of reach is one. `alone`, this is the
/// Library's only Device, so no other may hold one still.
fn no_copy(out: &Unreachable, alone: bool, since_ms: u64) -> Option<Alert> {
    let (files, gone) = (out.newest, out.newest_gone);
    let left_behind = files - gone;
    let newest_of = |n: u64| match (n == files, n) {
        (true, 1) => "its newest Version".to_owned(),
        (true, _) => "their newest Versions".to_owned(),
        (false, n) => format!("the newest Version of {n} of them"),
    };
    let mut why = Vec::new();
    if left_behind > 0 {
        why.push(format!(
            "a Store whose Device was removed still holds a Copy of {}, which counts again once \
             a Device adds that Store",
            newest_of(left_behind)
        ));
    }
    if gone > 0 {
        why.push(format!(
            "no Store is known to hold a Copy of {} that can still be read. {}A file you still \
             have is kept again once it is saved again at the same path in a watched folder",
            newest_of(gone),
            match alone {
                true => "",
                false => {
                    "A Device that has not synced since may still hold one, which counts again \
                     once it syncs. "
                }
            },
        ));
    }
    (files > 0).then(|| Alert {
        id: "no_copy".into(),
        kind: AlertKind::NoCopy,
        what: match files {
            1 => "1 File has no Copy left that a Device is known to reach".into(),
            n => format!("{n} Files have no Copy left that a Device is known to reach"),
        },
        since_ms,
        why: why.join("; "),
        store: None,
        data: AlertData {
            files: Some(files),
            left_behind: Some(left_behind),
            ..AlertData::default()
        },
    })
}

/// What is out of reach, and where every Version is if there is a `rule` to
/// measure it by, at one moment.
fn out_and_placements(
    library: &Library,
    rule: Option<fridrive_catalog::Rule>,
) -> Result<(Unreachable, Vec<fridrive_catalog::Placement>), RpcError> {
    let look = library.catalog.look(|view| {
        let placements = rule.map(|_| view.read(Placements)).transpose()?;
        Ok((view.read(OutOfReach)?, placements.unwrap_or_default()))
    });
    look.map_err(|e: fridrive_catalog::Error| internal(e))
}

/// How many Files have a Version short of the Library's Rule, and the
/// page of them `take` and `after` ask, as `status` and `short_files`
/// give them (`files_short_of`). `of` is what the caller read of the
/// Rule and the Stores, so a `status` reply measures its short Files
/// against the same Rule and Stores it gives.
fn short_of_rule(
    library: &Library,
    of: ShortOf<'_>,
    take: pages::Take,
    after: Option<&str>,
) -> Result<(u64, u64, pages::Page<ShortFile>), RpcError> {
    let catalog = &library.catalog;
    let jobs = catalog.read(Jobs).map_err(internal)?;
    let current = of.current;
    let health = &library.health;
    let asleep = |device: DeviceId| {
        let (last_sync_ms, failing) = health.device(device);
        failing.map(|_| last_sync_ms)
    };
    // The Jobs stuck (`Snapshot::stuck`), and the Devices passed over, as
    // the Mover finds them.
    let progress = catalog.read(JobProgress).map_err(internal)?;
    let (stuck, _) = health.stuck(&jobs, &progress);
    let heard = catalog.read(LastHeard).map_err(internal)?;
    let passed_over = |d: DeviceId| health.passed_over(d, heard.get(&d).copied());
    // A Store a Version's Copy waited in a day, unless the Planner does
    // not hand it on, as every Device holding it is passed over.
    let waited = |p: &fridrive_catalog::Placement| {
        if holders_passed_over(p, current, library.device, passed_over) {
            return None;
        }
        (stuck.iter())
            .find(|(v, _)| *v == p.version)
            .map(|&(_, s)| s)
    };
    files_short_of(catalog, of, waited, asleep, take, after)
}

/// What `Agent::alerts` goes by, as its caller read it.
struct AlertsOf<'a> {
    stores: &'a [StoreRecord],
    doing: &'a StoresHealth,
    /// The Rule, when the Stores cannot meet it, and what they lack.
    unmet: Option<(fridrive_catalog::Rule, &'a Unmeetable)>,
    /// What is out of reach, if it was read.
    out: Option<&'a Unreachable>,
    /// `rule_catching_up`, read before `out`.
    catching_up: bool,
}

/// What `files_short_of` measures Files against: the Rule, every Store,
/// this Device, the Stores of every current Device, what is out of reach, and
/// where every Version is.
struct ShortOf<'a> {
    rule: Option<fridrive_catalog::Rule>,
    stores: &'a [StoreRecord],
    here: DeviceId,
    current: &'a [StoreRecord],
    out: &'a Unreachable,
    placements: &'a [fridrive_catalog::Placement],
}

/// The most Files `list_files` looks at, and the most it reads, while the
/// Catalog waits: a few milliseconds' worth.
const LOOK_AT: usize = 4096;
const LOOK_READS: usize = 256;

/// A page of Files as `asked`. The Catalog is let go of now and then, so that
/// a search through a large Library holds up no write: each File is read in
/// one look with its place in the list, from which the next look goes on as
/// the next page does.
fn list_files(here: &get::Here, asked: ListFiles) -> Result<FileList, RpcError> {
    let ListFiles {
        after,
        limit,
        query,
        trashed,
        newest,
        unreached,
        ids,
    } = asked;
    let narrowed = query.is_some() || trashed || newest || unreached;
    let paged = after.is_some() || narrowed || !ids.is_empty();
    let take = pages::Take::asked(paged, limit)?;
    if !ids.is_empty() {
        if narrowed || ids.len() > PAGE_MOST as usize {
            return Err(invalid(
                Reason::BadParams,
                format!("`ids` are {PAGE_MOST} Files at most, and asked for alone"),
            ));
        }
        return files_by_id(here, ids, after, take);
    }
    // The last File given marks where a page ends: by path as bytes, then id,
    // as two Files share a path while the Review queue asks about them;
    // `newest`, by when it changed before those.
    let mut place = (after.as_deref())
        .map(|after| -> Result<Place, RpcError> {
            let (at_ms, after) = match newest {
                true => {
                    let (at_ms, after) = after.split_once('.').ok_or_else(pages::bad_cursor)?;
                    (at_ms.parse().map_err(|_| pages::bad_cursor())?, after)
                }
                false => (0, after),
            };
            let (path, id) = after.split_once('.').ok_or_else(pages::bad_cursor)?;
            Ok(Place {
                at_ms,
                path: PathBuf::from(std::ffi::OsString::from_vec(pages::bytes_of(path)?)),
                file: id.parse().map_err(|_| pages::bad_cursor())?,
            })
        })
        .transpose()?;
    let mut left = take.reading();
    let mut whole = false;
    let mut read = std::collections::VecDeque::new();
    let files = std::iter::from_fn(|| {
        while read.is_empty() && !whole && left > 0 {
            let look = here.catalog.look(|view| {
                let part = view.read(FilesFrom {
                    after: place.take(),
                    query: query.clone(),
                    trashed,
                    newest,
                    unreached,
                    most: left.min(LOOK_READS),
                    within: LOOK_AT,
                })?;
                for listed in part.files {
                    read.push_back(get::entry(view, here.vault_store, listed)?);
                }
                fridrive_catalog::Result::Ok(part.next)
            });
            match look {
                Ok(next) => place = next,
                Err(why) => {
                    whole = true;
                    return Some(Err(internal(why)));
                }
            }
            whole = place.is_none();
            left -= read.len();
        }
        read.pop_front().map(Ok)
    });
    let page = pages::take(
        take,
        files,
        |file| file,
        |file: &FileEntry| {
            let path = pages::bytes_cursor(file.path.as_os_str().as_bytes());
            match newest {
                // As `FilesFrom` orders them.
                true => {
                    let at_ms = file.trashed_ms.or(file.changed_ms).unwrap_or(0);
                    format!("{at_ms}.{path}.{}", file.id)
                }
                false => format!("{path}.{}", file.id),
            }
        },
    )?;
    Ok(FileList {
        files: page.items,
        next: page.next,
    })
}

/// The Files `ids`, past the one `after`.
fn files_by_id(
    here: &get::Here,
    mut ids: Vec<String>,
    after: Option<String>,
    take: pages::Take,
) -> Result<FileList, RpcError> {
    // Each once, or `after` would not say which of two it means.
    let mut named = std::collections::HashSet::new();
    ids.retain(|id| named.insert(id.clone()));
    let from = match after {
        Some(after) => {
            1 + (ids.iter().position(|id| *id == after)).ok_or_else(pages::bad_cursor)?
        }
        None => 0,
    };
    let files = (ids[from..].iter())
        .map(|id| id.parse())
        .collect::<Result<Vec<FileId>, _>>()
        .map_err(|_| invalid(Reason::BadParams, "`ids` are Files as `files` names them"))?;
    let mut read = Vec::new();
    for files in files.chunks(LOOK_READS) {
        read.extend(
            (here.catalog)
                .look(|view| {
                    (view.read(FilesById(files.to_vec()))?.into_iter())
                        .map(|listed| get::entry(view, here.vault_store, listed))
                        .collect::<fridrive_catalog::Result<Vec<_>>>()
                })
                .map_err(internal)?,
        );
    }
    let page = pages::take(take, read, Ok::<_, RpcError>, |file| file.id.clone())?;
    Ok(FileList {
        files: page.items,
        next: page.next,
    })
}

/// How many Files have a Version short of the Rule that is not `out` of reach,
/// how many of these have one that is too, and the page `take`
/// asks of them from past `after`, each with the fewest Copies, kinds of
/// media and offsite Copies any short Version has, and the Device it
/// waits for. A File stands where its first short Version stands in
/// history, and a page's cursor is that Version's id: a Version never
/// leaves history, so the cursor marks its place even once that Version
/// is no longer short. `waited` gives the Store a Version's Copy has
/// waited over a day in and is handed on from (`Snapshot::stuck`), and
/// `asleep` says when a Device was last seen if it is unreached now.
fn files_short_of(
    catalog: &Catalog,
    of: ShortOf<'_>,
    waited: impl Fn(&fridrive_catalog::Placement) -> Option<StoreId>,
    asleep: impl Fn(DeviceId) -> Option<Option<u64>>,
    take: pages::Take,
    after: Option<&str>,
) -> Result<(u64, u64, pages::Page<ShortFile>), RpcError> {
    let ShortOf {
        rule,
        stores,
        here,
        current,
        out,
        placements,
    } = of;
    let Some(rule) = rule else {
        let none = pages::Page {
            items: Vec::new(),
            next: None,
        };
        return Ok((0, 0, none));
    };
    let can_be_met = unmeetable(rule, current).is_none();
    // Where the page starts: past the Version the cursor names.
    let from = match after {
        None => 0,
        Some(after) => {
            let after: VersionId = after.parse().map_err(|_| pages::bad_cursor())?;
            (placements.iter())
                .position(|p| p.version == after)
                .ok_or_else(pages::bad_cursor)?
                + 1
        }
    };
    // Each File short, with where its first short Version stands.
    let mut order: Vec<(FileId, usize)> = Vec::new();
    let mut fewest: HashMap<FileId, (u32, u32, u32)> = HashMap::new();
    // The short Versions of each, to tell what they wait for.
    let mut versions: HashMap<FileId, Vec<&fridrive_catalog::Placement>> = HashMap::new();
    for (at, placement) in placements.iter().enumerate() {
        let short = rule.short(placement, stores);
        if short.copies.max(short.media).max(short.offsite) == 0
            || out.versions.contains(&placement.version)
        {
            continue;
        }
        // What it holds: what the Rule asks for, less what it is short of.
        let copies = u32::try_from(placement.stores.len()).unwrap_or(u32::MAX);
        let media = rule.media - short.media;
        let offsite = rule.offsite - short.offsite;
        let file = fewest.entry(placement.file).or_insert_with(|| {
            order.push((placement.file, at));
            (copies, media, offsite)
        });
        *file = (file.0.min(copies), file.1.min(media), file.2.min(offsite));
        versions.entry(placement.file).or_default().push(placement);
    }
    let make = |(file, at): (FileId, usize)| -> Result<(String, ShortFile), RpcError> {
        let path = match catalog
            .read(Get(file))
            .map_err(internal)?
            .and_then(|r| r.path)
        {
            Some(path) => path,
            // A File short has a Version, so this is never empty.
            None => (catalog.read(Versions(file)).map_err(internal)?.pop())
                .map(|newest| newest.path)
                .unwrap_or_default(),
        };
        let (copies, media, offsite) = fewest[&file];
        // It waits for a Device only when every short Version does.
        let mut waits = None;
        if can_be_met {
            for placement in &versions[&file] {
                waits = waits_for(rule, placement, stores, here, current, &asleep);
                if waits.is_none() {
                    break;
                }
            }
        }
        // The first Store a short Version's Copy waited in a day.
        let waited_in = (versions[&file].iter())
            .filter_map(|p| waited(p))
            .find_map(|id| stores.iter().find(|s| s.store == id))
            .map(|s| WaitedIn {
                id: s.store.to_string(),
                store: store_name(&s.kind),
                device: s.kind.device().to_string(),
            });
        let short = ShortFile {
            id: file.to_string(),
            path,
            copies,
            media,
            offsite,
            waits_for: waits.map(|device| WaitsFor {
                device: device.to_string(),
                last_seen_ms: asleep(device).flatten(),
            }),
            waited_in,
        };
        Ok((placements[at].version.to_string(), short))
    };
    let count = order.len() as u64;
    let unreached_too = (out.files.iter())
        .filter(|file| fewest.contains_key(file))
        .count() as u64;
    let past = order.into_iter().filter(|&(_, at)| at >= from);
    let page = pages::take(take, past, make, |(cursor, _)| cursor.clone())?;
    let page = pages::Page {
        items: page.items.into_iter().map(|(_, short)| short).collect(),
        next: page.next,
    };
    Ok((count, unreached_too, page))
}

/// A Store as `fri status` names it, such as `/media/b (local disk)`.
fn store_name(kind: &StoreKind) -> String {
    match kind {
        StoreKind::Vault { .. } => "the Vault".to_owned(),
        StoreKind::LocalDisk { path, .. } => format!("{} (local disk)", path.display()),
        StoreKind::Proton { folder, .. } => format!("{folder} (Proton Drive)"),
    }
}

/// A new random name for this run of the Agent (`Status::events_run`).
fn run_id() -> Result<String, String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| format!("no randomness available: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// A time in milliseconds since the Unix epoch as the Agent words it in
/// its own English messages, alerts and log lines: local, to the
/// millisecond. It implies nothing for clients, which format times
/// themselves from the milliseconds the protocol carries.
fn shown_time(ms: u64) -> String {
    use jiff::{Timestamp, tz::TimeZone};
    match Timestamp::from_millisecond(ms as i64) {
        Ok(t) => t
            .to_zoned(TimeZone::system())
            .strftime("%Y-%m-%d %H:%M:%S%.3f")
            .to_string(),
        Err(_) => format!("{ms} ms after 1970"),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Those of `stores` that `status` lists: all but the Vaults of other
/// Devices removed, which no Device can add.
fn listed(
    library: &Library,
    mut stores: Vec<StoreRecord>,
) -> Result<Vec<StoreRecord>, fridrive_catalog::Error> {
    let mut removed = library.catalog.read(Removed)?;
    removed.retain(|d| *d != library.device);
    stores.retain(|s| {
        !matches!(s.kind, StoreKind::Vault { .. }) || !removed.contains(&s.kind.device())
    });
    Ok(stores)
}

/// Every current Device's Stores, asleep or unplugged ones included: what
/// counts for what the Rule can have (ADR 0022, P5).
fn current_stores(stores: &[StoreRecord], devices: &[DeviceId]) -> Vec<StoreRecord> {
    (stores.iter())
        .filter(|s| devices.contains(&s.kind.device()))
        .cloned()
        .collect()
}

/// The Devices asking to join, as `status` lists them.
fn joins_asked(library: &Library) -> Result<Vec<JoinAsking>, fridrive_catalog::Error> {
    let asking = library.links.asking_to_join();
    let stores = match asking.iter().any(|a| a.recovered) {
        true => library.catalog.read(Stores)?,
        false => Vec::new(),
    };
    Ok((asking.into_iter())
        .map(|a| JoinAsking {
            id: a.id,
            device: a.device.to_string(),
            replaces: a.replaces.map(|d| d.to_string()),
            code: a.code,
            recovered: a.recovered,
            // As `approve` says them once it gave them up.
            gives_up: given_up(&stores, &a.stores, library.device),
            asked_ms: a.asked_ms,
            until_ms: a.until_ms,
            invite: a.invite,
        })
        .collect())
}

/// Those of `stores` that `this` Device reaches and a recovered one `asked`
/// for: approving that one gives them up to it (ADR 0023).
fn given_up(stores: &[StoreRecord], asked: &[StoreId], this: DeviceId) -> Vec<TakenStore> {
    (stores.iter())
        .filter(|s| asked.contains(&s.store) && s.kind.device() == this)
        .filter_map(|s| {
            let place = match &s.kind {
                StoreKind::Vault { .. } => return None,
                StoreKind::LocalDisk { path, .. } => StoreEntry::LocalDisk { path: path.clone() },
                StoreKind::Proton { folder, .. } => StoreEntry::Proton {
                    folder: folder.clone(),
                },
            };
            Some(TakenStore {
                store: s.store.to_string(),
                place,
                device: None,
            })
        })
        .collect()
}

/// A Store a recovered Device takes over, in words.
fn place_named(place: &StoreEntry) -> String {
    match place {
        StoreEntry::LocalDisk { path } => path.display().to_string(),
        StoreEntry::Proton { folder } => format!("{folder} in Proton Drive"),
        StoreEntry::Vault | StoreEntry::Other => "a Store".to_owned(),
    }
}

/// Whether the Device that gave `ticket` is one of this Library that does
/// not count this Device, which made or recovered it, approved, nor will by
/// syncing.
fn apart_from_asked(library: &Library, ticket: &str) -> Result<bool, RpcError> {
    let Ok(to) = link::ticket_addr(ticket) else {
        return Ok(false);
    };
    let to = DeviceId(*to.id.as_bytes());
    let devices = library.catalog.read(Devices).map_err(internal)?;
    Ok(to != library.device
        && devices.contains(&to)
        && library.catalog.apart_from(to).map_err(internal)?)
}

/// The Device of the Library named by its whole key, or the start of it,
/// as a person types it; a whole key never fits more than one.
fn named_device(view: &View, given: &str) -> Result<DeviceId, RpcError> {
    let start = given.trim().to_lowercase();
    let devices = view.read(Devices).map_err(internal)?;
    let matching: Vec<_> = (devices.into_iter())
        .filter(|d| !start.is_empty() && d.to_string().starts_with(&start))
        .collect();
    match matching[..] {
        [] => Err(no_such_device(given)),
        [one] => Ok(one),
        _ => Err(invalid(
            Reason::Ambiguous,
            format!("more than one Device starts with {given:?}; give more of its key"),
        )
        .candidates(matching.iter().map(DeviceId::to_string).collect())),
    }
}

/// The folder `named` as the Agent records it, if it is there. A disk may be
/// slow to say, so this is asked before the Catalog is held.
fn as_recorded(named: &str) -> PathBuf {
    let given = named.trim();
    std::fs::canonicalize(given).unwrap_or_else(|_| PathBuf::from(given))
}

/// The Store `named` as `status` shows it, which is `folder` as recorded, or
/// by its id or the start of it, where it is, and its Device, to be retired;
/// never a Vault.
fn removable_store(
    view: &View,
    named: &str,
    folder: &Path,
) -> Result<(StoreId, StoreEntry, DeviceId), RpcError> {
    let stores = view.read(Stores).map_err(internal)?;
    let given = named.trim();
    let id = given.to_lowercase();
    let matching: Vec<&StoreRecord> = (stores.iter())
        .filter(|s| {
            let place = match &s.kind {
                StoreKind::LocalDisk { path, .. } => path == folder || path == Path::new(given),
                StoreKind::Proton { folder, .. } => folder == given,
                StoreKind::Vault { .. } => false,
            };
            place || (id.len() >= REMOVAL_START && s.store.to_string().starts_with(&id))
        })
        .collect();
    let record = match matching[..] {
        [] if !id.is_empty() && (stores.iter()).any(|s| s.store.to_string().starts_with(&id)) => {
            return Err(too_short("a Store's id"));
        }
        [] => {
            return Err(rpc_error(
                RpcError::NOT_FOUND,
                Reason::NoSuchStore,
                format!("no Store of this Library is {named:?}"),
            ));
        }
        [one] => one,
        _ => {
            let each: Vec<String> = (matching.iter())
                .map(|s| format!("{} (Device {})", s.store, &s.kind.device().to_string()[..8]))
                .collect();
            return Err(invalid(
                Reason::Ambiguous,
                format!(
                    "{named:?} names {} Stores: {}; give the id of the one to retire",
                    matching.len(),
                    each.join(", ")
                ),
            )
            .candidates(matching.iter().map(|s| s.store.to_string()).collect()));
        }
    };
    let store = match &record.kind {
        StoreKind::Vault { device, .. } => {
            return Err(invalid(
                Reason::VaultNotRetired,
                "a Device's Vault is not retired; remove its Device instead",
            )
            .store(record.store)
            .device(device)
            .next(Next::RemoveDevice {
                device: device.to_string(),
            }));
        }
        StoreKind::LocalDisk { path, .. } => StoreEntry::LocalDisk { path: path.clone() },
        StoreKind::Proton { folder, .. } => StoreEntry::Proton {
            folder: folder.clone(),
        },
    };
    Ok((record.store, store, record.kind.device()))
}

/// The Device named by its key or the start of it, to be removed; never
/// `this` one.
fn removable(view: &View, this: DeviceId, named: &str) -> Result<DeviceId, RpcError> {
    if named.trim().chars().count() < REMOVAL_START {
        return Err(too_short("a Device's key"));
    }
    let removed = named_device(view, named)?;
    if removed == this {
        return Err(invalid(
            Reason::RemovesItself,
            "this is the Device asked; remove it from another Device",
        )
        .device(removed));
    }
    Ok(removed)
}

/// Records the Facts `work` gives, in the write that shows it the Catalog, so
/// nothing changes between the two; returns what else it gives.
async fn decide<T>(
    catalog: &Catalog,
    work: impl FnOnce(&View) -> Result<(Vec<Fact>, T), RpcError>,
) -> Result<T, RpcError> {
    (catalog.decide(Origin::User, work).await).map_err(internal)?
}

/// Refuses a step whose effect, marked `now`, is not the one `seen`, if the
/// client says which it was.
fn as_seen(seen: &Option<String>, now: &str) -> Result<(), RpcError> {
    match seen {
        Some(seen) if seen != now => Err(changed_since()),
        _ => Ok(()),
    }
}

/// The same for what it costs, `now`: that fewer Versions are lost, or left
/// with no Copy a Device reaches, than were shown is no reason to ask again,
/// as Copies of them are being made in the Stores left. Of each count, as one
/// can grow while another falls: a Copy a Device puts on its own disk takes a
/// Version from those lost with it, and it is out of reach all the same.
fn at_most_as_seen(seen: &Option<String>, now: &Cost) -> Result<(), RpcError> {
    let Some(seen) = seen else {
        return Ok(());
    };
    let parts = |seen: &str| {
        let (counts, mark) = seen.rsplit_once(' ')?;
        let counts: Result<Vec<u64>, _> = counts.split(' ').map(str::parse).collect();
        Some((<[u64; 4]>::try_from(counts.ok()?).ok()?, mark.to_owned()))
    };
    match (parts(seen), parts(&now.seen)) {
        (Some((counts, mark)), Some((counts_now, mark_now)))
            if mark == mark_now && counts_now.iter().zip(counts).all(|(now, was)| *now <= was) =>
        {
            Ok(())
        }
        _ => Err(changed_since()),
    }
}

fn changed_since() -> RpcError {
    rpc_error(
        RpcError::BUSY,
        Reason::ChangedSince,
        "what this does changed since it was shown; nothing was done",
    )
}

/// What a cost is of, for its mark.
#[derive(Default, serde::Serialize)]
struct Costing {
    removes_device: Option<String>,
    removes_store: Option<String>,
    lets_in: Option<String>,
    code: Option<String>,
}

/// `Cost::seen` for `cost`, that of `step`.
fn seen_as(step: &Costing, cost: &Cost) -> Result<String, RpcError> {
    let mark = mark(&(step, cost.unmeetable, &cost.stores))?;
    Ok(format!(
        "{} {} {} {} {mark}",
        cost.versions_lost, cost.files_lost, cost.versions_unreached, cost.files_unreached
    ))
}

fn cost_of_device(view: &View, device: DeviceId, uncounted: &Uncounted) -> Result<Cost, RpcError> {
    let mut cost = without_device(view, device, uncounted)?;
    let step = Costing {
        removes_device: Some(device.to_string()),
        ..Costing::default()
    };
    cost.seen = seen_as(&step, &cost)?;
    Ok(cost)
}

fn cost_of_store(view: &View, store: StoreId, uncounted: &Uncounted) -> Result<Cost, RpcError> {
    let stores = view.read(Stores).map_err(internal)?;
    // Those in a removed Device's Store count nowhere, but are lost with it
    // all the same.
    let unreached = (view.read(Unreached).map_err(internal)?.into_iter())
        .filter(|(_, held_in)| *held_in == store)
        .map(|(version, _)| version)
        .collect();
    let this = |s: &StoreRecord| s.store == store;
    let mut cost = without(view, &stores, this, this, &unreached, None, uncounted)?;
    let step = Costing {
        removes_store: Some(store.to_string()),
        ..Costing::default()
    };
    cost.seen = seen_as(&step, &cost)?;
    Ok(cost)
}

/// What approving the request `asking` costs, on the Device `this`.
fn cost_of_joining(
    view: &View,
    this: DeviceId,
    asking: &link::Asking,
    uncounted: &Uncounted,
) -> Result<Cost, RpcError> {
    let mut cost = match asking.replaces {
        Some(old) => without_device(view, old, uncounted)?,
        None => Cost::default(),
    };
    let stores = view.read(Stores).map_err(internal)?;
    cost.stores.extend(given_up(&stores, &asking.stores, this));
    cost.seen = joining_mark(asking.device, asking.replaces, &asking.code, &cost)?;
    Ok(cost)
}

/// The mark of `cost` as that of letting in `device` with `code`.
fn joining_mark(
    device: DeviceId,
    replaces: Option<DeviceId>,
    code: &str,
    cost: &Cost,
) -> Result<String, RpcError> {
    let step = Costing {
        removes_device: replaces.map(|old| old.to_string()),
        lets_in: Some(device.to_string()),
        code: Some(link::digits(code)),
        ..Costing::default()
    };
    seen_as(&step, cost)
}

/// What removing `device` costs, unmarked.
pub(crate) fn without_device(
    view: &View,
    device: DeviceId,
    uncounted: &Uncounted,
) -> Result<Cost, RpcError> {
    let stores = view.read(Stores).map_err(internal)?;
    let its = |s: &StoreRecord| s.kind.device() == device;
    let is_vault = |s: &StoreRecord| matches!(s.kind, StoreKind::Vault { .. });
    // Its Vault's Copies are lost; those in its other Stores do not count
    // until another Device adds them, and those that wait there are read by
    // none then. Once removed, none count already.
    let lost = |s: &StoreRecord| its(s) && is_vault(s);
    let mut cost = without(
        view,
        &stores,
        lost,
        its,
        &HashSet::new(),
        Some(device),
        uncounted,
    )?;
    let others: Vec<StoreId> = (stores.iter())
        .filter(|s| its(s) && !is_vault(s))
        .map(|s| s.store)
        .collect();
    cost.stores = given_up(&stores, &others, device);
    Ok(cost)
}

/// What it costs that the Stores `gone` picks take no more Copies and those
/// there no longer count, and that those in the Stores `lost` picks, some of
/// `gone`, are lost for good, with the Copies of the Versions `unreached`
/// in one of these that count nowhere already (`Unreached`). A Version is lost,
/// or out of reach, when no Copy that counts is left without these Stores
/// (`Placement::left_without`); and so is one that `device`, once removed, can
/// tell no Copy of any more, as this Device did not hear of any yet. The Copies
/// `left_out` are none of those left (#390).
fn without(
    view: &View,
    stores: &[StoreRecord],
    lost: impl Fn(&StoreRecord) -> bool,
    gone: impl Fn(&StoreRecord) -> bool,
    unreached: &HashSet<VersionId>,
    device: Option<DeviceId>,
    left_out: &Uncounted,
) -> Result<Cost, RpcError> {
    let rule = view.read(LibraryRule).map_err(internal)?;
    let devices = view.read(Devices).map_err(internal)?;
    let ids = |of: &dyn Fn(&StoreRecord) -> bool| -> Vec<StoreId> {
        (stores.iter().filter(|s| of(s))).map(|s| s.store).collect()
    };
    let (lost, uncounted) = (ids(&lost), ids(&gone));
    let out = view.read(OutOfReach).map_err(internal)?.versions;
    // Whether no Copy of it was told yet, by `device` that recorded it.
    let untold = |p: &fridrive_catalog::Placement| -> Result<bool, RpcError> {
        let none = p.stores.is_empty() && p.unmapped.is_empty() && !out.contains(&p.version);
        if device.is_none() || !none {
            return Ok(false);
        }
        let of = view.read(Versions(p.file)).map_err(internal)?;
        Ok((of.iter()).any(|v| v.version == p.version && v.recorded_by == device))
    };
    let (mut files_lost, mut files_unreached) = (HashSet::new(), HashSet::new());
    let (mut short, mut short_before) = (HashSet::new(), HashSet::new());
    let mut cost = Cost::default();
    for mut placement in view.read(Placements).map_err(internal)? {
        let is_short =
            |p: &fridrive_catalog::Placement| rule.is_some_and(|rule| rule.missing(p, stores) > 0);
        let unreached = unreached.contains(&placement.version);
        let held_in = |of: &[StoreId]| {
            (placement.stores.iter().chain(&placement.unmapped))
                .filter(|s| of.contains(s))
                .count()
                + usize::from(unreached)
        };
        let copies = held_in(&uncounted);
        let spared = copies == 0 && !untold(&placement)?;
        left_out.leave_out(&mut placement);
        if is_short(&placement) {
            short_before.insert(placement.file);
        }
        if spared {
            continue;
        }
        cost.copies += copies as u64;
        if !placement.left_without(&lost) {
            cost.versions_lost += 1;
            files_lost.insert(placement.file);
        }
        placement.stores.retain(|s| !uncounted.contains(s));
        if placement.stores.is_empty() {
            cost.versions_unreached += 1;
            files_unreached.insert(placement.file);
        }
        if is_short(&placement) {
            short.insert(placement.file);
        }
    }
    cost.files_lost = files_lost.len() as u64;
    cost.files_unreached = files_unreached.len() as u64;
    // Of a Version with no Copy in reach none can be made again.
    cost.files_short = (short.difference(&short_before))
        .filter(|file| !files_unreached.contains(file))
        .count() as u64;
    let current = current_stores(stores, &devices);
    let left: Vec<StoreRecord> = current.iter().filter(|s| !gone(s)).cloned().collect();
    cost.unmeetable = rule.is_some_and(|rule| {
        unmeetable(rule, &current).is_none() && unmeetable(rule, &left).is_some()
    });
    Ok(cost)
}

/// The Rule `set_rule` and `rule_effect` are asked for, if it can mean
/// anything, and `SetRule::seen`.
fn rule_asked(params: Value) -> Result<(fridrive_catalog::Rule, Option<String>), RpcError> {
    let SetRule { seen, .. } = parse(params.clone())?;
    // Which fills in what was left out.
    let Rule {
        min_copies,
        media,
        offsite,
    } = parse(params)?;
    let rule = fridrive_catalog::Rule {
        min_copies,
        media,
        offsite,
    };
    match rule.check() {
        Ok(()) => Ok((rule, seen)),
        Err(e) => Err(invalid(Reason::BadRule, e)),
    }
}

/// What setting `rule` would do, as this Device of `library`, on which the
/// Files `at_home` are at home, knows, having heard of the others as `heard_of`
/// tells. Which Copies each other Device releases none for, as it did not hear
/// of their Device for long, is not known here.
fn rule_effect(
    view: &View,
    library: &Library,
    heard_of: &HeardOf,
    at_home: &HashSet<FileId>,
    rule: fridrive_catalog::Rule,
) -> Result<RuleEffect, RpcError> {
    let this = library.device;
    let before = view.read(LibraryRule).map_err(internal)?;
    let devices = view.read(Devices).map_err(internal)?;
    let stores = view.read(Stores).map_err(internal)?;
    let placements = view.read(Placements).map_err(internal)?;
    let (mut short, mut copies_short) = (HashSet::new(), 0);
    let mut own = HashSet::new();
    let out = view.read(OutOfReach).map_err(internal)?.versions;
    for placement in &placements {
        if at_home.contains(&placement.file) {
            own.insert(placement.version);
        }
        // Of one out of reach none is made.
        if rule.missing(placement, &stores) == 0 || out.contains(&placement.version) {
            continue;
        }
        short.insert(placement.file);
        // One put already, which counts once its Store can be read by it,
        // is not made again.
        let mut held = placement.clone();
        held.stores.append(&mut held.unmapped);
        copies_short += u64::from(rule.missing(&held, &stores));
    }
    let vaults: HashMap<StoreId, DeviceId> = (stores.iter())
        .filter(|s| matches!(s.kind, StoreKind::Vault { .. }))
        .map(|s| (s.store, s.kind.device()))
        .collect();
    let mut kept = view.read(KeptInVaults).map_err(internal)?;
    kept.retain(|(version, vault)| vaults.get(vault) != Some(&this) || !own.contains(version));
    let mut snapshot = Snapshot {
        device: this,
        rule: None,
        placements,
        unreachable: Vec::new(),
        refused: HashSet::new(),
        removed: view.read(Removed).map_err(internal)?,
        passed_over: Vec::new(),
        stuck: HashSet::new(),
        kept: kept.into_iter().collect(),
        doubted: HashSet::new(),
        silent: HashSet::new(),
        stores,
    };
    let last_heard = view.read(LastHeard).map_err(internal)?;
    // As this Device's Mover releases (`let_go::as_recorded`).
    let doubted = lost_stores(library.home(), this, &snapshot.stores, &devices);
    let silent = heard_of.silent_vaults(this, &last_heard, &snapshot.stores);
    let mut let_go = Vec::new();
    for &device in &devices {
        snapshot.device = device;
        (snapshot.doubted, snapshot.silent) = match device == this {
            true => (doubted.clone(), silent.clone()),
            false => Default::default(),
        };
        snapshot.rule = before;
        let anyway: HashSet<VersionId> = released(&snapshot).into_iter().collect();
        snapshot.rule = Some(rule);
        let copies = (released(&snapshot).iter())
            .filter(|version| !anyway.contains(version))
            .count() as u64;
        if copies > 0 {
            let device = device.to_string();
            let_go.push(LetGo { device, copies });
        }
    }
    let current = current_stores(&snapshot.stores, &devices);
    let stores = fridrive_planner::settled(rule, this, &current);
    let mut effect = RuleEffect {
        instead_of: before.map(rule_of),
        unmeetable: unmeetable(rule, &current),
        files_short: short.len() as u64,
        copies_short,
        let_go,
        stores: stores.iter().map(|s| s.to_string()).collect(),
        seen: String::new(),
    };
    let lets_go: Vec<&String> = effect.let_go.iter().map(|l| &l.device).collect();
    effect.seen = mark(&(
        rule_of(rule),
        &effect.instead_of,
        &effect.unmeetable,
        lets_go,
        &effect.stores,
    ))?;
    Ok(effect)
}

/// The start of a key or id given to remove something by is too short.
fn too_short(what: &str) -> RpcError {
    invalid(
        Reason::TooShort,
        format!(
            "give at least {REMOVAL_START} characters of {what} to remove it, as \
             removing is for good"
        ),
    )
}

fn no_such_device(given: &str) -> RpcError {
    rpc_error(
        RpcError::NOT_FOUND,
        Reason::NoSuchDevice,
        format!("no Device in the Library is or starts with {given:?}"),
    )
}

/// Every Device of the Library, as `devices` lists them.
pub(crate) fn device_entries(
    library: &Library,
) -> Result<Vec<DeviceEntry>, fridrive_catalog::Error> {
    let details = library.catalog.read(DeviceDetails)?;
    let stores = library.catalog.read(Stores)?;
    let heard = library.catalog.read(LastHeard)?;
    let mut syncs = syncs(library, details.iter().map(|d| d.device).collect());
    Ok((details.into_iter())
        .map(|d| {
            let this = d.device == library.device;
            let mut reached: Vec<&StoreRecord> = (stores.iter())
                .filter(|s| s.kind.device() == d.device)
                .collect();
            // Its Vault first; the rest in the order they were added.
            reached.sort_by_key(|s| !matches!(s.kind, StoreKind::Vault { .. }));
            let device = d.device.to_string();
            // What it told of itself, over a Link or, for this one, here.
            let about = match this {
                true => Some(about::About::here()),
                false => library.links.told(d.device),
            };
            let about = about.unwrap_or_default();
            // A name merged from another Device is shown only if this one
            // would have taken it.
            let given = (d.name).filter(|n| fridrive_catalog::device_name(n).is_ok());
            DeviceEntry {
                this,
                name_given: given.is_some(),
                name: given.or(about.host),
                platform: about.platform,
                last_heard_ms: (!this).then(|| heard.get(&d.device).copied()).flatten(),
                stores: reached.iter().map(|s| s.store.to_string()).collect(),
                sync: (syncs.iter().position(|s| s.device == device)).map(|i| syncs.remove(i)),
                device,
            }
        })
        .collect())
}

/// The Catalog's Rule as the protocol says it, in `status`, the events,
/// Alerts and what `add_store` returns.
fn rule_of(rule: fridrive_catalog::Rule) -> Rule {
    Rule {
        min_copies: rule.min_copies,
        media: rule.media,
        offsite: rule.offsite,
    }
}

/// Whether this Device still catches up with the Device it joined
/// through, as `SyncStatus::catching_up` says of that Device, so the Rule
/// it holds may be older than the Library's.
fn rule_catching_up(library: &Library) -> bool {
    library.links.joining().is_some()
}

/// Every other Device of the Library, in the order they were approved,
/// and how syncing with it goes.
fn syncs(library: &Library, devices: Vec<DeviceId>) -> Vec<SyncStatus> {
    let joining = library.links.joining();
    (devices.into_iter())
        .filter(|d| *d != library.device)
        .map(|device| {
            let (last_sync_ms, failing) = library.health.device(device);
            SyncStatus {
                device: device.to_string(),
                last_sync_ms,
                failing,
                catching_up: joining == Some(device),
                held_back: library.health.held_back(device),
            }
        })
        .collect()
}

/// The Device `placement`'s Version waits for, when it is short only
/// because that Device is asleep or unreached. The Devices whose Stores
/// would lessen what it is short of must act, a Vault only as a last
/// resort, when no other Store would (ADR 0022); and one of them must hold
/// the Version in its Vault, or else fetch it from a Device that does.
/// When every Device acting is unreached, it waits for the first of them;
/// when none of them holds it and every Device holding it is unreached, for
/// the first of those.
fn waits_for(
    rule: fridrive_catalog::Rule,
    placement: &fridrive_catalog::Placement,
    stores: &[StoreRecord],
    here: DeviceId,
    current: &[StoreRecord],
    asleep: impl Fn(DeviceId) -> Option<Option<u64>>,
) -> Option<DeviceId> {
    let is_vault = |s: &StoreRecord| matches!(s.kind, StoreKind::Vault { .. });
    let helping: Vec<&StoreRecord> = (current.iter())
        .filter(|s| rule.helps(placement, stores, s.store))
        .collect();
    let others: Vec<&StoreRecord> = helping.iter().copied().filter(|s| !is_vault(s)).collect();
    let acting: Vec<DeviceId> = (if others.is_empty() { helping } else { others })
        .iter()
        .map(|s| s.kind.device())
        .collect();
    let awake = |d: &DeviceId| *d == here || asleep(*d).is_none();
    if !acting.iter().any(awake) {
        return acting.first().copied();
    }
    let holders: Vec<DeviceId> = (current.iter())
        .filter(|s| is_vault(s) && placement.stores.contains(&s.store))
        .map(|s| s.kind.device())
        .collect();
    if acting.iter().any(|d| holders.contains(d)) || holders.iter().any(awake) {
        return None;
    }
    holders.first().copied()
}

/// What the Stores `current` give toward `rule`, when they cannot meet it
/// whatever is placed: too few for its Copies (each Store holds a Version
/// once), of too few kinds of media, or too few offsite.
fn unmeetable(rule: fridrive_catalog::Rule, current: &[StoreRecord]) -> Option<Unmeetable> {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let mut kinds: Vec<_> = current.iter().map(|s| s.media).collect();
    kinds.sort();
    kinds.dedup();
    let stores = count(current.len());
    let offsite = count(current.iter().filter(|s| s.kind.offsite()).count());
    let met =
        stores >= rule.min_copies && count(kinds.len()) >= rule.media && offsite >= rule.offsite;
    if met {
        return None;
    }
    let media: Vec<Media> = kinds.into_iter().map(media).collect();
    // Each need counted after the ones before it: an offsite Store is
    // also a Store, and a cloud one a kind of media.
    let mut needs = Vec::new();
    let (mut more_stores, mut more_kinds, mut cloud) =
        (stores, count(media.len()), media.contains(&Media::Cloud));
    if offsite < rule.offsite {
        let more = rule.offsite - offsite;
        needs.push(Need::Offsite(more));
        more_stores += more;
        more_kinds += u32::from(!cloud);
        cloud = true;
    }
    if more_kinds < rule.media {
        let more = rule.media - more_kinds;
        let of = [Media::DeviceDisk, Media::ExternalDisk, Media::Cloud]
            .into_iter()
            .filter(|m| !media.contains(m) && (*m != Media::Cloud || !cloud))
            .collect();
        needs.push(Need::Media { more, of });
        more_stores += more;
    }
    if more_stores < rule.min_copies {
        needs.push(Need::Stores(rule.min_copies - more_stores));
    }
    let ways = needs.iter().map(ways).collect();
    // The most they can meet: as many Copies as there are Stores, a
    // Store holding one kind of media and offsite or not.
    let copies = rule.min_copies.min(stores).max(1);
    let meetable = Rule {
        min_copies: copies,
        media: rule.media.min(count(media.len())).min(copies).max(1),
        offsite: rule.offsite.min(offsite).min(copies),
    };
    Some(Unmeetable {
        stores,
        media,
        offsite,
        needs,
        ways,
        meetable: Some(meetable),
    })
}

/// The steps that each add one of `need` (ADR 0026, point 14). The
/// Agent never makes a `Need` or `Media` it does not know, so `Other`
/// has none.
fn ways(need: &Need) -> Vec<Next> {
    let adding = |media: &Media| match media {
        Media::DeviceDisk => Some(Next::Invite),
        Media::ExternalDisk => Some(Next::AddStore),
        Media::Cloud => Some(Next::AddProtonStore),
        Media::Other => None,
    };
    match need {
        // Proton Drive is the one offsite kind of Store there is.
        Need::Offsite(_) => vec![Next::AddProtonStore],
        Need::Media { of, .. } => of.iter().filter_map(adding).collect(),
        Need::Stores(_) => vec![Next::AddStore, Next::AddProtonStore, Next::Invite],
        Need::Other => Vec::new(),
    }
}

/// The parts of `rule` the Stores cannot meet, as the Rule's Alert says
/// them; `Unmeetable::needs` says what to add.
fn unmet_parts(rule: fridrive_catalog::Rule, have: &Unmeetable) -> String {
    let kinds = u32::try_from(have.media.len()).unwrap_or(u32::MAX);
    let mut parts = Vec::new();
    if have.stores < rule.min_copies {
        parts.push(format!("{} of {} Stores", have.stores, rule.min_copies));
    }
    if kinds < rule.media {
        parts.push(format!("{kinds} of {} kinds of media", rule.media));
    }
    if have.offsite < rule.offsite {
        parts.push(format!(
            "{} of {} offsite Stores",
            have.offsite, rule.offsite
        ));
    }
    parts.join("; ")
}

fn media(media: fridrive_catalog::Media) -> Media {
    match media {
        fridrive_catalog::Media::DeviceDisk => Media::DeviceDisk,
        fridrive_catalog::Media::ExternalDisk => Media::ExternalDisk,
        fridrive_catalog::Media::Cloud => Media::Cloud,
    }
}

/// Whether `store` is a local-disk Store this Device reaches, there now
/// (its marker in place), on the disk its Vault is on, `vault_disk`.
fn own_disk(library: &Library, store: &StoreRecord, vault_disk: Option<&str>) -> bool {
    found_media(&library.id, library.device, store, vault_disk)
        == Some(fridrive_catalog::Media::DeviceDisk)
}

/// The disk the Vault in `home` is on, by its path with symbolic links
/// resolved, as a Store's folder is: a home reached through a link to
/// another disk is on that disk.
fn vault_disk(home: &Path) -> Option<String> {
    disk::of(&std::fs::canonicalize(home).ok()?).ok()
}

/// Whether `store` is a local-disk Store the Device `device` of the Library
/// `library` reaches, there now (its marker in place).
fn here(library: &str, device: DeviceId, store: &StoreRecord) -> bool {
    let StoreKind::LocalDisk {
        device: reaches,
        path,
    } = &store.kind
    else {
        return false;
    };
    let marker = format!("{library} {}", store.store);
    *reaches == device && fridrive_store::LocalDisk::id_in(path).is_ok_and(|m| m == Some(marker))
}

/// The room on the disk `folder` is on.
fn space(folder: &Path) -> Option<Space> {
    let disk = rustix::fs::statvfs(folder).ok()?;
    Some(Space {
        free: disk.f_bavail.saturating_mul(disk.f_frsize),
        total: disk.f_blocks.saturating_mul(disk.f_frsize),
    })
}

/// The kind of media `store` is on, when it is a local-disk Store the
/// Device `device` of the Library `library` reaches, there now (its marker
/// in place): a Device disk on the disk its Vault is on, `vault_disk`, an
/// external disk elsewhere. `None` when that cannot be told, as for a disk
/// unplugged, whose empty mountpoint is on the Device's own disk.
fn found_media(
    library: &str,
    device: DeviceId,
    store: &StoreRecord,
    vault_disk: Option<&str>,
) -> Option<fridrive_catalog::Media> {
    let StoreKind::LocalDisk { path, .. } = &store.kind else {
        return None;
    };
    let vault_disk = vault_disk?;
    if !here(library, device, store) {
        return None;
    }
    Some(match disk::of(path).ok()? == vault_disk {
        true => fridrive_catalog::Media::DeviceDisk,
        false => fridrive_catalog::Media::ExternalDisk,
    })
}

/// What `StoreMedia` records each local-disk Store `device` reaches, there
/// now, is on, for those the Catalog counts otherwise (ADR 0022, #193): a
/// Store on the Vault's own disk fails with the Device, so it adds no kind
/// of media. Written only when it changed, so the log does not grow with
/// every look.
fn media_changes(
    library: &str,
    device: DeviceId,
    stores: &[StoreRecord],
    vault_disk: Option<&str>,
) -> Vec<Fact> {
    (stores.iter())
        .filter_map(|s| {
            let media = found_media(library, device, s, vault_disk)?;
            (media != s.media).then_some(Fact::StoreMedia {
                store: s.store,
                media,
            })
        })
        .collect()
}

/// `hello`: the newest version the client and this Agent both speak, or
/// which of them to update (ADR 0026). A client that names no versions,
/// as every one before ranges, speaks only `HELLO_WITHOUT_RANGE`.
fn hello(params: Value) -> Result<Value, RpcError> {
    let named = if params.is_null() {
        None
    } else {
        parse::<HelloParams>(params)?.protocols
    };
    let client = named.unwrap_or(ProtocolRange::only(HELLO_WITHOUT_RANGE));
    if client.min > client.max {
        return Err(invalid(
            Reason::BadParams,
            format!("no versions from {} to {}", client.min, client.max),
        ));
    }
    let ours = ProtocolRange::OURS;
    match ours.newest_shared(client) {
        Ok(protocol) => to_value(Hello {
            protocol,
            protocols: Some(ours),
        }),
        Err(update) => Err(RpcError::wrong_protocol(ours, client, update)),
    }
}

fn parse<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|e| invalid(Reason::BadParams, e.to_string()))
}

/// `parse`, reading params left out as every field left out, as a client
/// that gave none before a call took any sent none.
fn parse_or_default<T: serde::de::DeserializeOwned + Default>(
    params: Value,
) -> Result<T, RpcError> {
    match params {
        Value::Null => Ok(T::default()),
        params => parse(params),
    }
}

/// A path a client gave, resolved the way watched folders are, so a path
/// through a symbolic link finds the same Files.
fn resolved(path: &Path) -> Result<PathBuf, RpcError> {
    if !path.is_absolute() {
        return Err(not_absolute(path));
    }
    fridrive_protocol::resolve(path).map_err(|why| invalid(Reason::CannotOpen, why).path(path))
}

/// The folder a client gave, absolute, resolved and there.
fn a_folder(folder: &Path) -> Result<PathBuf, RpcError> {
    if !folder.is_absolute() {
        return Err(not_absolute(folder));
    }
    let resolved = std::fs::canonicalize(folder).map_err(|e| {
        invalid(
            Reason::CannotOpen,
            format!("cannot open {}: {e}", folder.display()),
        )
        .path(folder)
    })?;
    if !resolved.is_dir() {
        return Err(invalid(
            Reason::NotAFolder,
            format!("{} is not a folder", resolved.display()),
        )
        .path(resolved));
    }
    Ok(resolved)
}

fn not_absolute(path: &Path) -> RpcError {
    invalid(
        Reason::NotAbsolute,
        format!("{} is not an absolute path", path.display()),
    )
    .path(path)
}

fn own_storage(folder: &Path, home: &Path) -> RpcError {
    invalid(
        Reason::OwnStorage,
        format!(
            "{} overlaps FriDrive's own storage {}",
            folder.display(),
            home.display()
        ),
    )
    .path(folder)
}

/// A Store's refusal, as the error a client is given.
fn store_error(e: fridrive_store::Error) -> RpcError {
    use fridrive_store::{Error, Unusable};
    let reason = match &e {
        Error::SignedOut => {
            return rpc_error(RpcError::SIGNED_OUT, Reason::SignedOut, e.to_string());
        }
        Error::Unusable(Unusable::AnotherStore, _) => Reason::OtherLibraryStore,
        Error::Unusable(Unusable::NotThere, _) => Reason::StoreNotThere,
        Error::Unusable(Unusable::TakesNoWrites, _) => Reason::TakesNoWrites,
        Error::Unusable(Unusable::Full, _) => Reason::StoreFull,
        Error::Stopped => return internal("the Agent stopped this call"),
        Error::Differs(_) | Error::NoCatalogCopy(_) | Error::Failed(_) => Reason::StoreUnusable,
    };
    invalid(reason, e.to_string())
}

fn invalid(reason: Reason, message: impl Into<String>) -> RpcError {
    rpc_error(RpcError::INVALID_PARAMS, reason, message)
}

fn join_failed(why: String) -> RpcError {
    rpc_error(RpcError::JOIN_FAILED, Reason::JoinFailed, why)
}

/// How a request to join ended, as an error with its reason.
fn join_ended(ended: link::Ended) -> RpcError {
    match ended {
        link::Ended::Refused(why) => rpc_error(RpcError::JOIN_FAILED, Reason::JoinRefused, why),
        link::Ended::Lapsed(why) => rpc_error(RpcError::JOIN_FAILED, Reason::JoinLapsed, why),
        link::Ended::Failed(why) => join_failed(why),
    }
}

/// Whether one folder is inside the other, or they are the same.
fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn library_exists() -> RpcError {
    rpc_error(
        RpcError::LIBRARY_EXISTS,
        Reason::LibraryExists,
        "this Device already has a Library; nothing was changed",
    )
}

fn no_library() -> RpcError {
    rpc_error(
        RpcError::NO_LIBRARY,
        Reason::NoLibrary,
        "there is no Library on this Device yet",
    )
}

fn internal(why: impl std::fmt::Display) -> RpcError {
    rpc_error(RpcError::INTERNAL, Reason::Internal, why.to_string())
}

/// A reply as JSON. One that cannot be written is answered `INTERNAL`
/// rather than left unanswered.
fn to_value(value: impl serde::Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|e| internal(format!("the reply cannot be written: {e}")))
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!(
            "fridrive-agent {} (protocol {PROTOCOL_VERSION})",
            env!("CARGO_PKG_VERSION")
        );
        return;
    }
    if let Err(e) = home().and_then(run) {
        eprintln!("fridrive-agent: {e}");
        std::process::exit(1);
    }
}

/// Runs the Agent of `home` until it is asked to stop. Its Proton Drive
/// calls end then; what else runs on a thread of its own is waited for,
/// with the lock held until all of it is done, so no other Agent starts on
/// this home while any of this one still runs.
fn run(home: PathBuf) -> Result<(), String> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&home)
        .map_err(|e| format!("cannot create {}: {e}", home.display()))?;
    let _lock = lock(&home)?;
    #[cfg(debug_assertions)]
    start_children_for_test();
    reached::start_proton(&home);
    let runtime = tokio::runtime::Runtime::new().map_err(|e| format!("cannot start: {e}"))?;
    let ran = runtime.block_on(listen(home));
    reached::stop_proton();
    drop(runtime);
    ran
}

/// For a test of an Agent killed as it starts other programs: runs the
/// program the environment variable `FRIDRIVE_TEST_CHILDREN` names, over
/// and over, several at once, until the Agent ends (debug builds only).
#[cfg(debug_assertions)]
fn start_children_for_test() {
    let Some(program) = std::env::var_os("FRIDRIVE_TEST_CHILDREN") else {
        return;
    };
    for _ in 0..8 {
        let mut child = std::process::Command::new(&program);
        child
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        std::thread::spawn(move || while child.status().is_ok() {});
    }
}

/// Opens the Library and answers every client until asked to stop.
async fn listen(home: PathBuf) -> Result<(), String> {
    let library = Library::open(&home).await?;
    let socket = socket_path(&home);
    let listener = bind(&socket)?;
    // Timed and numbered, so a log the service manager keeps appending to
    // tells one start from the next.
    eprintln!(
        "fridrive-agent: started at {} (pid {}), listening on {}",
        jiff::Timestamp::now(),
        std::process::id(),
        socket.display()
    );

    let publishing = tokio::sync::Mutex::new(events::State::new(&home));
    let agent = Arc::new(Agent {
        home,
        library: Arc::new(tokio::sync::Mutex::new(library)),
        joining: tokio::sync::Mutex::new(None),
        unmeetable_since: std::sync::Mutex::new(None),
        no_copy_since: std::sync::Mutex::new(None),
        events: tokio::sync::broadcast::Sender::new(events::KEPT),
        events_seq: AtomicU64::new(0),
        events_run: run_id()?,
        publishing,
        library_set: Arc::new(tokio::sync::Notify::new()),
        asked: Arc::default(),
        joins: Arc::new(joins::Joins::new()),
        phrase_check: std::sync::Mutex::new(Vec::new()),
    });
    tokio::spawn(events::publish(agent.clone()));
    let shutdown = async {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("can listen for SIGTERM");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    };
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let agent = agent.clone();
                    tokio::spawn(async move { serve(agent, stream).await });
                }
                Err(e) => eprintln!("fridrive-agent: accept failed: {e}"),
            },
            _ = &mut shutdown => break,
        }
    }
    let _ = std::fs::remove_file(&socket);
    Ok(())
}

/// How long a held lock is waited for, and how often it is tried meanwhile.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
const LOCK_RETRY: std::time::Duration = std::time::Duration::from_millis(100);

/// Takes the Agent's lock on `home` for as long as the returned file lives,
/// so only one Agent ever runs per home, even when two start at once.
///
/// A held lock is waited for a little (`LOCK_WAIT`): an Agent that was
/// killed can leave it held for a moment. The lock belongs to the open
/// file, which a program the Agent starts shares from its fork until its
/// exec closes it. An Agent still stopping holds it too, until all it runs
/// is done. The lock stays a `flock`, though an `fcntl` lock is not shared
/// that way: it would not exclude an older Agent's `flock`.
fn lock(home: &Path) -> Result<File, String> {
    let path = home.join("agent.lock");
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let began = std::time::Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if began.elapsed() < LOCK_WAIT => {
                std::thread::sleep(LOCK_RETRY);
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                // Nothing is open yet that exiting here would leave behind.
                eprintln!(
                    "fridrive-agent: another Agent is already running for {}",
                    home.display()
                );
                std::process::exit(fridrive_protocol::EXIT_ALREADY_RUNNING);
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(format!("cannot lock {}: {e}", path.display()));
            }
        }
    }
}

/// Binds the socket. Called with the lock held, so any socket file already
/// there was left by an Agent that died.
fn bind(socket: &Path) -> Result<UnixListener, String> {
    fridrive_protocol::check_socket_path(socket)?;
    match std::fs::remove_file(socket) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(format!(
                "cannot remove stale socket {}: {e}",
                socket.display()
            ));
        }
    }
    let listener = UnixListener::bind(socket)
        .map_err(|e| format!("cannot listen on {}: {e}", socket.display()))?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("cannot restrict {}: {e}", socket.display()))?;
    Ok(listener)
}

/// The most calls one connection runs at once; past it, the next is
/// refused (`too_many_calls`). `cancel` and `subscribe` are always taken.
const CALLS_AT_ONCE: usize = 64;

fn too_many_calls() -> RpcError {
    rpc_error(
        RpcError::BUSY,
        Reason::TooManyCalls,
        format!("this connection already runs {CALLS_AT_ONCE} calls; try again once one ends"),
    )
}

/// For a test of when a call waits: while the file the environment
/// variable `var` names exists, the call waits here, having made
/// `<file>.waiting` to say so; one that says `once` lets one call by, and is
/// emptied (debug builds only).
async fn wait_for_test(var: &str) {
    #[cfg(debug_assertions)]
    if let Some(file) = std::env::var_os(var) {
        let file = PathBuf::from(file);
        if file.exists() {
            let mut waiting = file.clone().into_os_string();
            waiting.push(".waiting");
            let _ = std::fs::write(waiting, b"");
        }
        while file.exists() {
            if std::fs::read(&file).is_ok_and(|says| says == b"once") {
                let _ = std::fs::write(&file, b"");
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = var;
}

/// The calls `start` runs as operations (ADR 0026), and whether each can
/// stop: a folder added is watched from the moment it is asked, and an
/// un-watching, a restore, a join or an approval goes on once asked.
fn operation(method: &str) -> Option<bool> {
    match method {
        method::GET
        | method::RECOVER
        | method::ADD_PROTON_STORE
        | method::PROTON_SIGN_IN
        | method::JOIN_FINISH => Some(true),
        method::ADD | method::REMOVE_FOLDER | method::RESTORE | method::JOIN | method::APPROVE => {
            Some(false)
        }
        _ => None,
    }
}

async fn serve(agent: Arc<Agent>, stream: UnixStream) {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    // Replies and events share the one writer. Bounded, so a client that
    // stops reading holds back only its own events (`events::forward`).
    let (out, mut lines) = tokio::sync::mpsc::channel::<Vec<u8>>(events::QUEUED);
    let writer = tokio::spawn(async move {
        while let Some(mut line) = lines.recv().await {
            let written = write.write_all(&line).await;
            // A reply can hold the Recovery phrase (`init`).
            zeroize::Zeroize::zeroize(&mut line);
            if written.is_err() {
                break;
            }
        }
    });
    // Each call runs on its own task, so a slow one holds up no other.
    let calls = Arc::new(Calls::default());
    let room = Arc::new(tokio::sync::Semaphore::new(CALLS_AT_ONCE));
    let mut forwarding = None;
    loop {
        let (reply, close) = match read_line(&mut reader).await {
            Ok(Line::Text(mut line)) => {
                let request = request(&line);
                // A request can carry the Recovery phrase.
                zeroize::Zeroize::zeroize(&mut line);
                let reply = match request {
                    Err(reply) => Some(*reply),
                    Ok((id, method, params)) => match method.as_str() {
                        // Heard from before the reply goes, so nothing
                        // after it is missed.
                        method::SUBSCRIBE => {
                            if forwarding.is_none() {
                                let heard = agent.events.subscribe();
                                forwarding =
                                    Some(tokio::spawn(events::forward(heard, out.clone())));
                                events::round(&agent, false).await;
                            }
                            id.map(|id| Response::ok(id, Value::Null))
                        }
                        method::CANCEL => id.map(|id| match cancel(&calls, params) {
                            Ok(value) => Response::ok(id, value),
                            Err(error) => Response::err(id, error),
                        }),
                        // Refused rather than waited for, so the connection
                        // still reads `cancel`, `subscribe` and its close.
                        _ if room.available_permits() == 0 => {
                            let mut params = params;
                            fridrive_protocol::wipe(&mut params);
                            id.map(|id| Response::err(id, too_many_calls()))
                        }
                        method::START => {
                            let permit = room.clone().try_acquire_owned().expect("one is free");
                            start(&agent, &calls, &out, id, params, permit).await
                        }
                        _ => {
                            let permit = room.clone().try_acquire_owned().expect("one is free");
                            let (agent, calls, out) = (agent.clone(), calls.clone(), out.clone());
                            tokio::spawn(async move {
                                let (key, op) = calls.plain();
                                let mut result = answer_call(agent, method, params, op).await;
                                calls.end(key);
                                drop(permit);
                                match (id, &mut result) {
                                    (Some(id), _) => {
                                        let _ = out.send(reply_line(response(id, result))).await;
                                    }
                                    (None, Ok(value)) => fridrive_protocol::wipe(value),
                                    (None, Err(_)) => {}
                                }
                            });
                            None
                        }
                    },
                };
                (reply, false)
            }
            Ok(Line::TooLong) => (
                Some(Response::err(
                    Value::Null,
                    rpc_error(
                        RpcError::INVALID_REQUEST,
                        Reason::TooLong,
                        "request is too long",
                    ),
                )),
                true,
            ),
            Ok(Line::Closed) | Err(_) => break,
        };
        if let Some(reply) = reply
            && out.send(reply_line(reply)).await.is_err()
        {
            break;
        }
        if close {
            break;
        }
    }
    // Nobody is left to hear how the calls end: they stop, where they can.
    calls.cancel_all();
    if let Some(forwarding) = forwarding {
        forwarding.abort();
    }
    // What was queued is written before the connection closes; calls
    // still running write nothing more once it is.
    drop(out);
    let _ = writer.await;
}

/// The line for `reply`, or for an error with its id where that would be
/// longer than a client reads (`MAX_LINE`); what it held is wiped, as `init`'s
/// holds the Recovery phrase. The writer wipes the line once written.
fn reply_line(mut reply: Response) -> Vec<u8> {
    let mut line = serde_json::to_vec(&reply).unwrap_or_else(|e| {
        let error = internal(format!("the reply cannot be written: {e}"));
        let refused = Response::err(reply.id.clone(), error);
        serde_json::to_vec(&refused).unwrap_or_default()
    });
    if let Some(result) = reply.result.as_mut() {
        fridrive_protocol::wipe(result);
    }
    if line.len() > MAX_LINE {
        let error = too_long(line.len());
        zeroize::Zeroize::zeroize(&mut line);
        let error = Response::err(reply.id, error);
        line = serde_json::to_vec(&error).unwrap_or_default();
        // The id itself is as long as that.
        if line.len() > MAX_LINE {
            let error = Response {
                id: Value::Null,
                ..error
            };
            line = serde_json::to_vec(&error).unwrap_or_default();
        }
    }
    line.push(b'\n');
    line
}

/// The error in place of a reply whose line, of `bytes`, no client would read.
fn too_long(bytes: usize) -> RpcError {
    rpc_error(
        RpcError::INTERNAL,
        Reason::ReplyTooLong,
        format!(
            "the reply is too long to send ({bytes} bytes); this is a fault in FriDrive, \
             please report it"
        ),
    )
}

/// Runs one call on a task of its own. A call that panics is answered
/// `INTERNAL`, so its client never waits for a reply that cannot come.
async fn answer_call(
    agent: Arc<Agent>,
    method: String,
    params: Value,
    op: Op,
) -> Result<Value, RpcError> {
    let task = tokio::spawn(async move {
        // For a test of a call that panics (debug builds only).
        #[cfg(debug_assertions)]
        if std::env::var_os("FRIDRIVE_TEST_PANIC_METHOD").is_some_and(|m| m == method.as_str()) {
            panic!("`{method}` panics, as FRIDRIVE_TEST_PANIC_METHOD asks");
        }
        agent.handle(&method, params, &op).await
    });
    task.await.unwrap_or_else(|e| {
        Err(internal(if e.is_panic() {
            "the Agent failed while answering this call; its log says where"
        } else {
            "the Agent stopped this call"
        }))
    })
}

fn response(id: Value, result: Result<Value, RpcError>) -> Response {
    match result {
        Ok(value) => Response::ok(id, value),
        Err(error) => Response::err(id, error),
    }
}

/// Starts the call `params` names as an operation: the reply, with its
/// id, goes before any of its events.
async fn start(
    agent: &Arc<Agent>,
    calls: &Arc<Calls>,
    out: &tokio::sync::mpsc::Sender<Vec<u8>>,
    id: Option<Value>,
    mut params: Value,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> Option<Response> {
    // Taken out, never parsed into a copy, and wiped unless run:
    // `recover`'s hold the Recovery phrase.
    let mut inner = params
        .get_mut("params")
        .map(Value::take)
        .unwrap_or(Value::Null);
    let method = params
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned);
    fridrive_protocol::wipe(&mut params);
    let mut refused = |error| {
        fridrive_protocol::wipe(&mut inner);
        id.clone().map(|id| Response::err(id, error))
    };
    let Some(method) = method else {
        return refused(rpc_error(
            RpcError::INVALID_PARAMS,
            Reason::BadParams,
            "start takes the method to run and its parameters",
        ));
    };
    let Some(stoppable) = operation(&method) else {
        return refused(rpc_error(
            RpcError::INVALID_PARAMS,
            Reason::NotAnOperation,
            format!("`{method}` is not a long call that can be started"),
        ));
    };
    let (key, operation, op) = calls.start(out.clone(), stoppable);
    agent.settle(&method, &op);
    if let Some(id) = id {
        let started = to_value(fridrive_protocol::Started {
            operation: operation.clone(),
        });
        if out.send(reply_line(response(id, started))).await.is_err() {
            calls.end(key);
            fridrive_protocol::wipe(&mut inner);
            return None;
        }
    }
    let (agent, calls, out) = (agent.clone(), calls.clone(), out.clone());
    tokio::spawn(async move {
        let result = answer_call(agent, method, inner, op).await;
        calls.end(key);
        drop(permit);
        let (result, error) = match result {
            Ok(value) => (Some(value), None),
            Err(error) => (None, Some(error)),
        };
        let ended = fridrive_protocol::Event::OperationEnded {
            operation,
            result,
            error,
        };
        let _ = out.send(operations::line(ended)).await;
    });
    None
}

fn cancel(calls: &Calls, params: Value) -> Result<Value, RpcError> {
    let fridrive_protocol::CancelOperation { operation } = parse(params)?;
    match calls.cancel(&operation) {
        Some(stopping) => to_value(fridrive_protocol::Cancelled { stopping }),
        None => Err(rpc_error(
            RpcError::NOT_FOUND,
            Reason::NoSuchOperation,
            format!("no operation {operation} of this connection is running"),
        )),
    }
}

/// One JSON-RPC 2.0 request: its id (none for a notification, which gets
/// no reply), method and parameters; or the reply refusing it.
fn request(line: &[u8]) -> Result<(Option<Value>, String, Value), Box<Response>> {
    let not_json = |e: serde_json::Error| {
        let error = rpc_error(RpcError::PARSE_ERROR, Reason::NotJson, e.to_string());
        Box::new(Response::err(Value::Null, error))
    };
    // A `Value` keeps the last of a key given twice; which one a call acts
    // on must not hang on that, as for a path's `bytes` (ADR 0026).
    serde_json::from_slice::<KeysOnce>(line).map_err(not_json)?;
    let mut message: Value = serde_json::from_slice(line).map_err(not_json)?;
    // Taken out, so the message keeps no copy of what `handle` wipes.
    let params = message.get_mut("params").map(Value::take);
    let id = message.get("id").cloned();
    let valid_id = matches!(
        id,
        None | Some(Value::Null | Value::Number(_) | Value::String(_))
    );
    let is_v2 = message.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
    let method = message.get("method").and_then(Value::as_str);
    let (Some(method), true, true) = (method, valid_id, is_v2) else {
        let error = rpc_error(
            RpcError::INVALID_REQUEST,
            Reason::NotJsonRpc,
            "not a JSON-RPC 2.0 request",
        );
        return Err(Box::new(Response::err(id.unwrap_or(Value::Null), error)));
    };
    Ok((id, method.to_owned(), params.unwrap_or(Value::Null)))
}

/// JSON with no key given twice in one object, read for that alone.
struct KeysOnce;

impl<'de> serde::Deserialize<'de> for KeysOnce {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<KeysOnce, D::Error> {
        d.deserialize_any(KeysOnce)
    }
}

impl<'de> serde::de::Visitor<'de> for KeysOnce {
    type Value = KeysOnce;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON with no key given twice in one object")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<KeysOnce, A::Error> {
        let mut seen = std::collections::HashSet::new();
        while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
            if !seen.insert(key.clone()) {
                return Err(serde::de::Error::custom(format!(
                    "the key `{key}` is given twice in one object"
                )));
            }
            map.next_value::<KeysOnce>()?;
        }
        Ok(KeysOnce)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<KeysOnce, A::Error> {
        while seq.next_element::<KeysOnce>()?.is_some() {}
        Ok(KeysOnce)
    }

    fn visit_bool<E>(self, _: bool) -> Result<KeysOnce, E> {
        Ok(KeysOnce)
    }
    fn visit_i64<E>(self, _: i64) -> Result<KeysOnce, E> {
        Ok(KeysOnce)
    }
    fn visit_u64<E>(self, _: u64) -> Result<KeysOnce, E> {
        Ok(KeysOnce)
    }
    fn visit_f64<E>(self, _: f64) -> Result<KeysOnce, E> {
        Ok(KeysOnce)
    }
    fn visit_str<E>(self, _: &str) -> Result<KeysOnce, E> {
        Ok(KeysOnce)
    }
    fn visit_unit<E>(self) -> Result<KeysOnce, E> {
        Ok(KeysOnce)
    }
}

/// Every error the Agent sends names its reason (ADR 0026).
fn rpc_error(code: i64, reason: Reason, message: impl Into<String>) -> RpcError {
    RpcError::new(code, message).because(reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file keeps changing only after a minute, and other Devices' words
    /// take a recovery, so the whole order is shown here.
    #[test]
    fn what_only_keeps_changing_comes_after_every_other_problem() {
        let problem = |kind, device: Option<&str>, path: Option<&str>| Problem {
            kind,
            path: path.map(PathBuf::from),
            device: device.map(str::to_owned),
            what: String::new(),
        };
        let expected = [
            problem(ProblemKind::TakeoverUnreadable, None, Some("/z/takeover")),
            problem(ProblemKind::RemovedBy, Some("aa"), None),
            problem(ProblemKind::NotApprovedBy, Some("aa"), None),
            problem(ProblemKind::RemovedBy, Some("bb"), None),
            problem(ProblemKind::WatcherStopped, None, None),
            problem(ProblemKind::CannotWatch, None, None),
            problem(ProblemKind::CannotRecord, None, Some("/b/file")),
            problem(ProblemKind::CannotWatch, None, Some("/c")),
            problem(ProblemKind::CannotList, None, Some("/c")),
            problem(ProblemKind::FolderMissing, None, Some("/z")),
            problem(ProblemKind::Other, None, Some("/a")),
            problem(ProblemKind::KeepsChanging, None, Some("/a/1")),
            problem(ProblemKind::KeepsChanging, None, Some("/a/2")),
        ];
        let mut problems = expected.to_vec();
        problems.reverse();
        problems.sort_by(|a, b| place(a).cmp(&place(b)));
        assert_eq!(problems, expected);
    }

    /// Only a fault makes a reply that long, so no call can show it.
    #[test]
    fn a_reply_too_long_to_send_becomes_an_error_with_its_id() {
        let long = Value::String("x".repeat(MAX_LINE));
        let refused = |reply| {
            let line = reply_line(reply);
            assert!(line.len() < 1000);
            assert_eq!(line.last(), Some(&b'\n'));
            let reply: Response = serde_json::from_slice(&line).unwrap();
            let error = reply.error.unwrap();
            assert_eq!(error.code, RpcError::INTERNAL);
            assert_eq!(error.reason(), Reason::ReplyTooLong);
            assert!(error.message.contains("too long to send"), "{error:?}");
            assert!(reply.result.is_none());
            reply.id
        };
        assert_eq!(refused(Response::ok(7.into(), long.clone())), 7);
        assert_eq!(refused(Response::ok(long, Value::Null)), Value::Null);

        // The longest a client still reads goes as it is.
        let empty = reply_line(Response::ok(7.into(), "".into())).len() - 1;
        let fits = Value::String("x".repeat(MAX_LINE - empty));
        let line = reply_line(Response::ok(7.into(), fits.clone()));
        assert_eq!(line.len(), MAX_LINE + 1);
        let reply: Response = serde_json::from_slice(&line).unwrap();
        assert_eq!(reply.result, Some(fits));
    }
}
