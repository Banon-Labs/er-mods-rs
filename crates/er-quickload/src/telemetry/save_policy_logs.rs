#[allow(unused_imports)]
use super::*;

/// Read-only save-data snapshot: confirm GameDataMan (`game_data_man_ptr_or_null()`) and its `CS::ProfileSummary`
/// container (`+SLOT_MANAGER_CONTAINER_OFFSET`) are built cold, read the per-slot
/// active bytes the char-mount gate (`0x67c500`) checks via `byte[profile+slot+8]`,
/// and read the save-mgr deserialize-ready handle (`[mgr+0xdf0]`, the gate fast-path).
/// Every access is a fault-tolerant `ReadProcessMemory` -- no game-state mutation.
pub(crate) fn write_save_data_snapshot_telemetry(body: &mut String) {
    /// Null pointer sentinel for the chased singleton reads.
    const NULL_POINTER_VALUE: usize = 0;
    /// ProfileSummary per-slot active-byte array base (getter reads `byte[profile+slot+8]`).
    const PROFILE_SLOT_ACTIVE_ARRAY_OFFSET: usize = core::mem::size_of::<usize>();
    /// Save-mgr deserialize-ready handle (gate `0x67c500` fast-path `[mgr+0xdf0]`).
    const GAME_MAN_DESERIALIZE_READY_DF0_OFFSET: usize =
        core::mem::offset_of!(GameManSaveSnapshotLayout, deserialize_ready);

    let Ok(base) = crate::game_module_base() else {
        body.push_str("  \"save_snapshot_available\": false,\n");
        return;
    };

    let game_data_man = crate::game_data_man_ptr_or_null();
    let profile_summary = if game_data_man == NULL_POINTER_VALUE {
        NULL_POINTER_VALUE
    } else {
        unsafe { crate::safe_read_usize(game_data_man + crate::SLOT_MANAGER_CONTAINER_OFFSET) }
            .unwrap_or(NULL_POINTER_VALUE)
    };
    let slot_active_bytes = if profile_summary == NULL_POINTER_VALUE {
        None
    } else {
        unsafe { crate::safe_read_usize(profile_summary + PROFILE_SLOT_ACTIVE_ARRAY_OFFSET) }
    };
    let save_mgr = crate::game_man_ptr_or_null();
    let deserialize_ready = if save_mgr == NULL_POINTER_VALUE {
        None
    } else {
        unsafe { crate::safe_read_usize(save_mgr + GAME_MAN_DESERIALIZE_READY_DF0_OFFSET) }
    };

    // FD4 async-IO drain subsystem (read-only). The save-IO queue workers live in the global thread
    // pool [0x14485a178] (2.7.2.0; built by 1.16.2 0x14240afe0), not in the worker manager. The
    // "stream task" is fromsoftware-rs's `runtime_heap_allocator` (DLAllocator), always non-null,
    // so `fd4_stream_task_present` carries no signal.
    const FD4_IO_POOL_RVA: usize = RuntimeGlobalRva::Fd4IoPool as usize;
    // The object is SaveLoad2::SLSystemImpl, not an FD4 IO worker manager.
    const FD4_IO_WORKER_MANAGER_RVA: usize = RuntimeGlobalRva::SaveLoad2SlSystemImpl as usize;
    const IO_DEVICE_SINGLETON_RVA: usize = RuntimeGlobalRva::IoDeviceSingleton as usize;
    const IO_DEVICE_INFLIGHT_10_OFFSET: usize =
        core::mem::offset_of!(IoDeviceSnapshotLayout, inflight);
    const IO_DEVICE_REQHANDLE_20_OFFSET: usize =
        core::mem::offset_of!(IoDeviceSnapshotLayout, request_handle);
    let io_pool = unsafe {
        crate::safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            FD4_IO_POOL_RVA,
            "FD4_IO_POOL_RVA",
        ))
    }
    .unwrap_or(NULL_POINTER_VALUE);
    let io_worker_manager = unsafe {
        crate::safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            FD4_IO_WORKER_MANAGER_RVA,
            "FD4_IO_WORKER_MANAGER_RVA",
        ))
    }
    .unwrap_or(NULL_POINTER_VALUE);
    let stream_task = crate::runtime_heap_allocator_ptr_or_null();
    let io_device = unsafe {
        crate::safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            IO_DEVICE_SINGLETON_RVA,
            "IO_DEVICE_SINGLETON_RVA",
        ))
    }
    .unwrap_or(NULL_POINTER_VALUE);
    let io_inflight = if io_device == NULL_POINTER_VALUE {
        None
    } else {
        unsafe { crate::safe_read_usize(io_device + IO_DEVICE_INFLIGHT_10_OFFSET) }
    };
    let io_reqhandle = if io_device == NULL_POINTER_VALUE {
        None
    } else {
        unsafe { crate::safe_read_usize(io_device + IO_DEVICE_REQHANDLE_20_OFFSET) }
    };

    body.push_str("  \"save_snapshot_available\": true,\n");
    body.push_str(&format!(
        "  \"fd4_io_pool_present\": {},\n",
        io_pool != NULL_POINTER_VALUE
    ));
    body.push_str(&format!(
        "  \"fd4_io_worker_manager_present\": {},\n",
        io_worker_manager != NULL_POINTER_VALUE
    ));
    body.push_str(&format!(
        "  \"fd4_stream_task_present\": {},\n",
        stream_task != NULL_POINTER_VALUE
    ));
    body.push_str(&format!(
        "  \"io_device_present\": {},\n",
        io_device != NULL_POINTER_VALUE
    ));
    body.push_str(&format!(
        "  \"io_device_inflight_10\": {},\n",
        io_inflight.map_or_else(|| "null".to_owned(), |value| format!("\"{value:#x}\""))
    ));
    body.push_str(&format!(
        "  \"io_device_reqhandle_20\": {},\n",
        io_reqhandle.map_or_else(|| "null".to_owned(), |value| format!("\"{value:#x}\""))
    ));
    body.push_str(&format!(
        "  \"game_data_man_present\": {},\n",
        game_data_man != NULL_POINTER_VALUE
    ));
    body.push_str(&format!(
        "  \"profile_summary_present\": {},\n",
        profile_summary != NULL_POINTER_VALUE
    ));
    body.push_str(&format!(
        "  \"profile_slot_active_bytes_qword\": {},\n",
        slot_active_bytes.map_or_else(|| "null".to_owned(), |value| format!("\"{value:#x}\""))
    ));
    body.push_str(&format!(
        "  \"game_save_deserialize_ready_df0\": {},\n",
        deserialize_ready.map_or_else(|| "null".to_owned(), |value| format!("\"{value:#x}\""))
    ));
    // The GR_System_Message id (0 = none) the game fetched for a "save data is corrupted" dialog
    // (the save was read but rejected on validate/write). See CORRUPTED_SAVE_MSG_IDS.
    body.push_str(&format!(
        "  \"oracle_corrupted_save_seen_id\": {},\n  \"oracle_corrupted_save_load_failed_seen_id\": {},\n  \"oracle_corrupted_save_seen_count\": {},\n  \"oracle_corrupted_save_seen_caller_rva\": \"{:#x}\",\n",
        crate::CORRUPTED_SAVE_SEEN_ID.load(Ordering::SeqCst),
        crate::CORRUPTED_SAVE_LOAD_FAILED_SEEN_ID.load(Ordering::SeqCst),
        crate::CORRUPTED_SAVE_SEEN_COUNT.load(Ordering::SeqCst),
        crate::CORRUPTED_SAVE_SEEN_CALLER_RVA.load(Ordering::SeqCst)
    ));
    // Privacy-policy gate (bd privacy-policy-gated-on-character-presence-confirmed-2026-06-23): the
    // Bandai-Namco privacy policy boot screen appears iff the active ProfileSummary exists but reports
    // zero active slots. With a profile load expected, `true` means the summary was not populated
    // before the title gate, so the menu / Continue / ProfileSelect path will not be reached. Fix the
    // profile read/summary-population precondition, not the policy UI.
    let privacy_policy_gate = profile_summary != NULL_POINTER_VALUE
        && slot_active_bytes == Some(0)
        && !crate::save_override_telemetry_only();
    body.push_str(&format!(
        "  \"oracle_privacy_policy_gate\": {privacy_policy_gate},\n"
    ));
    // Splash skip: the je->jg branch flip inside STEP_BeginLogo, read from .text each frame (it can
    // be reverted by Arxan or another mod):
    //   jg (0x7f) = patch live -> STEP_BeginLogo skips the ESRB/illegal-copy logo build and the
    //               title advances SetState(2)->(3) without them;
    //   je (0x74) = unpatched -> splash will play;
    //   anything else = corrupted/reverted.
    // apply_splash_skip runs at DLL attach, before the title runs state 2.
    if let Some(address) = er_title_flow::splash_skip_je_address() {
        let splash_byte = unsafe { crate::safe_read_u8(address) }.unwrap_or(0);
        body.push_str(&format!(
            "  \"oracle_splash_skip_armed\": {},\n  \"oracle_splash_skip_patch_byte\": \"{:#x}\",\n",
            splash_byte == crate::SPLASH_SKIP_REPLACEMENT_JG,
            splash_byte
        ));
    }
    // Wwise PostEvent submissions (e.g. startup/title-logo music). The hook forwards every event.
    body.push_str(&format!(
        "  \"oracle_sound_post_event_hook_installed\": {},\n  \"oracle_sound_post_event_hits\": {},\n  \"oracle_sound_post_event_muted_hits\": {},\n  \"oracle_sound_post_event_forwarded_hits\": {},\n  \"oracle_sound_post_event_first_id\": {},\n  \"oracle_sound_post_event_last_id\": {},\n  \"oracle_sound_post_event_first_muted_id\": {},\n  \"oracle_sound_post_event_last_muted_id\": {},\n  \"oracle_sound_post_event_last_playing_id\": {},\n  \"oracle_sound_post_event_last_game_object\": \"{:#x}\",\n  \"oracle_sound_post_event_last_flags\": \"{:#x}\",\n  \"oracle_sound_post_event_last_caller_rva\": \"{:#x}\",\n",
        crate::SOUND_POST_EVENT_CORE_INSTALLED.load(Ordering::SeqCst) != 0,
        crate::SOUND_POST_EVENT_HITS.load(Ordering::SeqCst),
        crate::SOUND_POST_EVENT_MUTED_HITS.load(Ordering::SeqCst),
        crate::SOUND_POST_EVENT_FORWARDED_HITS.load(Ordering::SeqCst),
        crate::SOUND_POST_EVENT_FIRST_ID.load(Ordering::SeqCst),
        crate::SOUND_POST_EVENT_LAST_ID.load(Ordering::SeqCst),
        crate::SOUND_POST_EVENT_FIRST_MUTED_ID.load(Ordering::SeqCst),
        crate::SOUND_POST_EVENT_LAST_MUTED_ID.load(Ordering::SeqCst),
        crate::SOUND_POST_EVENT_LAST_PLAYING_ID.load(Ordering::SeqCst),
        crate::SOUND_POST_EVENT_LAST_GAME_OBJECT.load(Ordering::SeqCst),
        crate::SOUND_POST_EVENT_LAST_FLAGS.load(Ordering::SeqCst),
        crate::SOUND_POST_EVENT_LAST_CALLER_RVA.load(Ordering::SeqCst)
    ));
}

pub(crate) fn telemetry_path() -> PathBuf {
    std::env::var_os("ER_QUICKLOAD_TELEMETRY_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("er-quickload-telemetry.json"))
}

pub(crate) fn write_policy_oracle_snapshot(reason: &str) {
    let path = telemetry_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let seamless_loaded = seamless_coop_loaded();
    let policy_total_builds = POLICY_TOS_TITLE_TOTAL_BUILDS.load(Ordering::SeqCst);
    let policy_any_seen = policy_total_builds != MENU_TRACE_UNSEEN_SEQ;
    let server_status_total_seen = SERVER_STATUS_TOTAL_SEEN.load(Ordering::SeqCst);
    let server_status_any_seen = server_status_total_seen != MENU_TRACE_UNSEEN_SEQ;
    let body = format!(
        "{{\n  \"player_available\": false,\n  \"player_seen\": false,\n  \"runtime_mode\": \"{}\",\n  \"seamless_coop_loaded\": {},\n  \"telemetry_source\": \"policy_oracle_snapshot\",\n  \"telemetry_snapshot_reason\": \"{}\",\n  \"simulated_button_presses_total\": 0,\n  \"oracle_policy_window_total_builds\": {},\n  \"oracle_policy_window_any_seen\": {},\n  \"oracle_policy_window_ptr\": {},\n  \"oracle_policy_window_vtable\": {},\n  \"oracle_policy_window_stack_arg0\": {},\n  \"oracle_policy_window_backing_flag_ptr\": {},\n  \"oracle_policy_window_stored_backing_flag_ptr\": {},\n  \"oracle_policy_window_backing_flag_value\": {},\n  \"oracle_policy_window_requested_flag_value\": {},\n  \"oracle_policy_window_caller_rva\": {},\n  \"oracle_policy_ctor_wrapper_hits\": {},\n  \"oracle_policy_ctor_wrapper_caller_rva\": {},\n  \"oracle_policy_selector_wrapper_hits\": {},\n  \"oracle_policy_selector_wrapper_caller_rva\": {},\n  \"oracle_policy_selector_ctor_hits\": {},\n  \"oracle_policy_selector_ctor_requested_flag_value\": {},\n  \"oracle_policy_selector_ctor_caller_rva\": {},\n  \"oracle_policy_status_predicate_hits\": {},\n  \"oracle_policy_status_predicate_caller_rva\": {},\n  \"oracle_policy_flag_setter_hits\": {},\n  \"oracle_policy_flag_setter_caller_rva\": {},\n  \"oracle_server_status_total_seen\": {},\n  \"oracle_server_status_any_seen\": {},\n  \"oracle_server_status_state\": {},\n  \"oracle_server_status_text_id\": {}\n}}\n",
        if seamless_loaded {
            RUNTIME_MODE_SEAMLESS
        } else {
            RUNTIME_MODE_VANILLA_OR_UNKNOWN
        },
        seamless_loaded,
        json_escape(reason),
        policy_total_builds,
        policy_any_seen,
        POLICY_TOS_TITLE_LAST_THIS.load(Ordering::SeqCst),
        POLICY_TOS_TITLE_LAST_VTABLE.load(Ordering::SeqCst),
        POLICY_TOS_TITLE_LAST_STACK_ARG0.load(Ordering::SeqCst),
        POLICY_TOS_TITLE_LAST_BACKING_FLAG_PTR.load(Ordering::SeqCst),
        POLICY_TOS_TITLE_LAST_STORED_BACKING_FLAG_PTR.load(Ordering::SeqCst),
        POLICY_TOS_TITLE_LAST_BACKING_FLAG_VALUE.load(Ordering::SeqCst),
        POLICY_TOS_TITLE_LAST_REQUESTED_FLAG_VALUE.load(Ordering::SeqCst),
        POLICY_TOS_TITLE_LAST_CALLER_RVA.load(Ordering::SeqCst),
        POLICY_TOS_TITLE_WRAPPER_HITS.load(Ordering::SeqCst),
        POLICY_TOS_TITLE_WRAPPER_LAST_CALLER_RVA.load(Ordering::SeqCst),
        POLICY_TOS_SELECTOR_WRAPPER_HITS.load(Ordering::SeqCst),
        POLICY_TOS_SELECTOR_WRAPPER_LAST_CALLER_RVA.load(Ordering::SeqCst),
        POLICY_TOS_SELECTOR_CTOR_HITS.load(Ordering::SeqCst),
        POLICY_TOS_SELECTOR_CTOR_LAST_REQUESTED_FLAG_VALUE.load(Ordering::SeqCst),
        POLICY_TOS_SELECTOR_CTOR_LAST_CALLER_RVA.load(Ordering::SeqCst),
        POLICY_TOS_STATUS_HITS.load(Ordering::SeqCst),
        POLICY_TOS_STATUS_LAST_CALLER_RVA.load(Ordering::SeqCst),
        POLICY_TOS_FLAG_SETTER_HITS.load(Ordering::SeqCst),
        POLICY_TOS_FLAG_SETTER_LAST_CALLER_RVA.load(Ordering::SeqCst),
        server_status_total_seen,
        server_status_any_seen,
        SERVER_STATUS_LAST_STATE.load(Ordering::SeqCst),
        SERVER_STATUS_LAST_TEXT_ID.load(Ordering::SeqCst)
    );
    let tmp_path = path.with_extension("json.tmp");
    if fs::write(&tmp_path, body).is_ok() {
        let _ = fs::rename(tmp_path, path);
    }
    write_bootstrap_event(BOOTSTRAP_EVENT_POLICY_TELEMETRY_SNAPSHOT, reason);
}

pub(crate) fn command_path() -> PathBuf {
    std::env::var_os("ER_QUICKLOAD_COMMAND_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("er-quickload-command.txt"))
}

pub(crate) fn json_escape(value: &str) -> String {
    value
        .chars()
        .flat_map(|character| match character {
            '\\' => "\\\\".chars().collect::<Vec<_>>(),
            '"' => "\\\"".chars().collect::<Vec<_>>(),
            '\n' => "\\n".chars().collect::<Vec<_>>(),
            '\r' => "\\r".chars().collect::<Vec<_>>(),
            '\t' => "\\t".chars().collect::<Vec<_>>(),
            character if character.is_control() => format!("\\u{:04x}", character as u32)
                .chars()
                .collect::<Vec<_>>(),
            character => vec![character],
        })
        .collect()
}

// ENV-gate RATIONALE: ER_QUICKLOAD_CRASH_LOG_PATH is an explicit diagnostic/runtime probe switch; default behavior remains off unless the operator intentionally stages the gate.
pub(crate) fn crash_log_path() -> PathBuf {
    std::env::var("ER_QUICKLOAD_CRASH_LOG_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            // The same name the crash-logger enable sentinel (crash_logger_enabled) and the probe's
            // per-run truncation use.
            game_directory_path()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("er-quickload-crash-log.txt")
        })
}

/// Process epoch for the `[+<elapsed_ms>ms] ` log prefix, set lazily on the first log call. The lock
/// is never held across a file write.
static PROCESS_LOG_EPOCH: Mutex<Option<Instant>> = Mutex::new(None);

/// Elapsed milliseconds since the process-log epoch. Also stamps the input-trace JSONL rows, so
/// they share the `[+Nms]` debug-log clock.
pub(crate) fn process_log_elapsed_ms() -> u128 {
    let mut guard = match PROCESS_LOG_EPOCH.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    let epoch = guard.get_or_insert_with(Instant::now);
    epoch.elapsed().as_millis()
}

/// Local wall-clock stamp `YYYY-MM-DD HH:MM:SS:cc` (cc = centiseconds). The `[+Nms]` epoch resets
/// every process, so this is what tells two runs apart.
#[cfg(windows)]
fn wall_clock_stamp() -> String {
    let mut st = SystemTimeMin::default();
    unsafe { GetLocalTime(&mut st) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}:{:02}",
        st.w_year,
        st.w_month,
        st.w_day,
        st.w_hour,
        st.w_minute,
        st.w_second,
        st.w_milliseconds / 10
    )
}

#[cfg(not(windows))]
fn wall_clock_stamp() -> String {
    "0000-00-00 00:00:00:00".to_owned()
}

/// md5 (hex) of the DLL's own on-disk image (`GetModuleFileNameW(SELF_DLL_BASE)`), matching the
/// built DLL's `md5sum`.
#[cfg(windows)]
fn compute_dll_md5() -> Option<String> {
    use std::os::windows::ffi::OsStringExt;
    let base = SELF_DLL_BASE.load(Ordering::SeqCst);
    if base == 0 || base == NULL_MODULE_BASE {
        return None;
    }
    let mut buf = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(base as isize, buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 || len as usize >= buf.len() {
        return None;
    }
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize]));
    let bytes = std::fs::read(&path).ok()?;
    let digest = er_save_loader::bnd4::md5_digest(&bytes);
    let mut hex = String::with_capacity(32);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    Some(hex)
}

#[cfg(not(windows))]
fn compute_dll_md5() -> Option<String> {
    None
}

/// Full DLL md5 hex, cached on first success (`"unknown"` until the self-base is recorded).
fn dll_md5_hex() -> &'static str {
    static DLL_MD5: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(cached) = DLL_MD5.get() {
        return cached;
    }
    match compute_dll_md5() {
        Some(hex) => {
            let _ = DLL_MD5.set(hex);
            DLL_MD5.get().map(String::as_str).unwrap_or("unknown")
        }
        None => "unknown",
    }
}

/// Short per-line DLL tag: the first 8 hex of the md5 (the header carries the full one).
fn dll_md5_short() -> &'static str {
    let full = dll_md5_hex();
    full.get(..8).unwrap_or(full)
}

/// Common line prefix: `[+<elapsed>ms] <wall-clock> dll:<short>`. `[+Nms]` stays first so existing
/// `^\[\+(\d+)ms\]`-anchored readers keep working; the wall-clock + build tag follow.
fn log_line_prefix() -> String {
    format!(
        "[+{}ms] {} dll:{}",
        process_log_elapsed_ms(),
        wall_clock_stamp(),
        dll_md5_short()
    )
}

/// Header written the first time a log file is opened this run: full DLL md5, wall-clock, and
/// `resolved_path`, the absolute path this handle opened.
fn write_log_header(file: &mut std::fs::File, resolved_path: &std::path::Path) {
    use std::io::Write;
    let _ = writeln!(
        file,
        "===== er-quickload log opened {} dll_md5={} (per-line tag `dll:{}`) path={}; [+Nms] = elapsed since this process's first log line =====",
        wall_clock_stamp(),
        dll_md5_hex(),
        dll_md5_short(),
        resolved_path.display()
    );
}

/// Fresh per process, like `append_autoload_debug`: the first line of a run truncates the file
/// (the previous run's survives one generation as `.log.prev`), later lines append.
pub(crate) fn append_crash_log(args: std::fmt::Arguments<'_>) {
    use std::io::Write;
    static HEADER: std::sync::Once = std::sync::Once::new();
    let prefix = log_line_prefix();
    let path = crash_log_path();
    if let Some(mut file) = er_game_base::log::open_fresh_run_append(&path) {
        HEADER.call_once(|| write_log_header(&mut file, &path));
        let _ = writeln!(file, "{prefix} {args}");
    }
}

/// Loading-screen portrait capture check, run every time a portrait RGBA is about to be stored.
/// Records the capture dims and neutral-color fraction (strided sample), latches the first version
/// that was neutral or small, and returns `false` (hold the previous frame) only for our neutral
/// texture. Small captures are still published (the 56x56 native source is scaled up on purpose).
pub(crate) fn note_ls_portrait_capture(w: u32, h: u32, px: &[u8]) -> bool {
    let texels = (w as usize) * (h as usize);
    if texels == 0 || px.len() < texels * 4 {
        return false;
    }
    let [nr, ng, nb, _] = STATS_PANEL_BG_RGBA;
    let tol: i32 = 8;
    let stride = (texels / 2000).max(1);
    let (mut sampled, mut neutral) = (0usize, 0usize);
    let mut i = 0usize;
    while i < texels {
        let b = i * 4;
        let (r, g, bl) = (px[b] as i32, px[b + 1] as i32, px[b + 2] as i32);
        if (r - nr as i32).abs() <= tol
            && (g - ng as i32).abs() <= tol
            && (bl - nb as i32).abs() <= tol
        {
            neutral += 1;
        }
        sampled += 1;
        i += stride;
    }
    let neutral_pct = (neutral * 100).checked_div(sampled).unwrap_or(0);
    LS_PORTRAIT_LAST_W.store(w as usize, Ordering::SeqCst);
    LS_PORTRAIT_LAST_H.store(h as usize, Ordering::SeqCst);
    LS_PORTRAIT_LAST_NEUTRAL_PCT.store(neutral_pct, Ordering::SeqCst);
    // The caller bumps the version right after the store; close enough for a first-seen stamp.
    let version = LOADING_BG_PORTRAIT_RGBA_VERSION
        .load(Ordering::SeqCst)
        .max(1);
    let is_neutral = neutral_pct >= 90;
    let is_small = w.max(h) <= LS_PORTRAIT_SMALL_MAX_SIDE;
    if is_neutral {
        let _ = LS_PORTRAIT_NEUTRAL_LEAK_SEEN_VERSION.compare_exchange(
            0,
            version,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    } else if is_small {
        let _ = LS_PORTRAIT_TOO_SMALL_SEEN_VERSION.compare_exchange(
            0,
            version,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }
    // Small captures only latch their semaphore; they are not rejected.
    let _ = is_small;
    let publishable = !is_neutral;
    if !publishable {
        LS_PORTRAIT_REJECTED_PUBLISHES.fetch_add(1, Ordering::SeqCst);
        // Stamp why (neutral share) and when (version), and split warm-up rejects from mid-window
        // ones (see `reject_is_warmup`).
        er_telemetry_core::counters::LS_PORTRAIT_REJECT_LAST_VERSION
            .store(version, Ordering::SeqCst);
        er_telemetry_core::counters::LS_PORTRAIT_REJECT_LAST_NEUTRAL_PCT
            .store(neutral_pct, Ordering::SeqCst);
        let warmup = reject_is_warmup(
            LOADING_BG_PORTRAIT_RGBA_VERSION.load(Ordering::SeqCst),
            er_telemetry_core::counters::LS_PORTRAIT_REJECT_PUBLISH_BASELINE.load(Ordering::SeqCst),
        );
        if warmup {
            er_telemetry_core::counters::LS_PORTRAIT_REJECTS_BEFORE_WINDOW_PUBLISH
                .fetch_add(1, Ordering::SeqCst);
        } else {
            er_telemetry_core::counters::LS_PORTRAIT_REJECTS_AFTER_WINDOW_PUBLISH
                .fetch_add(1, Ordering::SeqCst);
        }
    }
    publishable
}

/// Is a rejected capture pipeline warm-up rather than a fault?
///
/// Before this window's first clean publish the offscreen RT is still the blank background, so a
/// 90%-or-more neutral frame is expected; after it, a refusal means the pipeline began emitting blanks
/// mid-window (a defect). `LOADING_BG_PORTRAIT_RGBA_VERSION` is cumulative for the process, so it
/// is compared against the window's own baseline, not 0.
fn reject_is_warmup(published_rgba_version: usize, window_baseline: usize) -> bool {
    published_rgba_version <= window_baseline
}

#[cfg(test)]
mod portrait_reject_attribution_tests {
    use super::reject_is_warmup;

    #[test]
    fn a_reject_before_this_window_published_is_warmup() {
        assert!(reject_is_warmup(0, 0));
    }

    #[test]
    fn a_reject_after_this_window_published_is_not_warmup() {
        assert!(!reject_is_warmup(1, 0));
        assert!(!reject_is_warmup(1540, 1400));
    }

    #[test]
    fn a_later_windows_warmup_is_still_warmup() {
        // Window 2 opens at cumulative version 1400.
        assert!(reject_is_warmup(1400, 1400));
    }
}

/// Default-off gate for the `append_autoload_debug` firehose: the game-dir marker file
/// `er-quickload-autoload-debug.txt` (env vars do not cross me3/Proton), checked once. Logging
/// only; no game behavior. Registered in `.auto/marker_file_gate_baseline.json` diagnostic_gates.
fn autoload_debug_log_enabled() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| {
        game_directory_path()
            .map(|dir| dir.join("er-quickload-autoload-debug.txt").exists())
            .unwrap_or(false)
    })
}

const AUTOLOAD_DEBUG_LOG_FILE_NAME: &str = "er-quickload-autoload-debug.log";

/// The autoload debug log: `ER_QUICKLOAD_AUTOLOAD_DEBUG_PATH` if set, else beside the enabling
/// marker in `game_directory_path()` (under me3/Proton the process CWD is the APPDATA save
/// directory), else the bare relative name.
fn autoload_debug_log_path() -> PathBuf {
    if let Ok(explicit) = std::env::var("ER_QUICKLOAD_AUTOLOAD_DEBUG_PATH") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    game_directory_path()
        .map(|dir| dir.join(AUTOLOAD_DEBUG_LOG_FILE_NAME))
        .unwrap_or_else(|| PathBuf::from(AUTOLOAD_DEBUG_LOG_FILE_NAME))
}

/// Nested `append_autoload_debug` calls refused by [`AutoloadDebugReentryGuard`].
static AUTOLOAD_DEBUG_REENTRANT_DROPS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

std::thread_local! {
    /// True while this thread is somewhere inside `append_autoload_debug`.
    static AUTOLOAD_DEBUG_IN_PROGRESS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks a thread as being inside `append_autoload_debug` for as long as the guard is alive.
///
/// Both file operations the logger performs reach `kernel32!CreateFileW` (the marker gate's
/// `.exists()` probe and the log's `OpenOptions::open`), which `install_save_file_core_hooks`
/// detours in every save mode, and the detour logs. So the logger re-enters itself on the same
/// thread while holding a `OnceLock` initializer or the log `Mutex`, neither re-entrant: the game
/// hangs at boot. Nested lines are dropped and counted.
struct AutoloadDebugReentryGuard;

impl AutoloadDebugReentryGuard {
    /// `None` when this thread is already inside `append_autoload_debug`, or when the thread-local
    /// flag is unreachable (thread teardown), which counts as nested.
    fn enter() -> Option<Self> {
        let entered = AUTOLOAD_DEBUG_IN_PROGRESS
            .try_with(|in_progress| !in_progress.replace(true))
            .unwrap_or(false);
        if entered {
            Some(Self)
        } else {
            AUTOLOAD_DEBUG_REENTRANT_DROPS.fetch_add(1, Ordering::SeqCst);
            None
        }
    }
}

impl Drop for AutoloadDebugReentryGuard {
    fn drop(&mut self) {
        let _ = AUTOLOAD_DEBUG_IN_PROGRESS.try_with(|in_progress| in_progress.set(false));
    }
}

// ENV-gate RATIONALE: ER_QUICKLOAD_AUTOLOAD_DEBUG_PATH is an explicit diagnostic/runtime probe switch; default behavior remains off unless the operator intentionally stages the gate.
pub(crate) fn append_autoload_debug(args: std::fmt::Arguments<'_>) {
    // The guard comes before the marker gate, whose own `.exists()` probe re-enters through the
    // `CreateFileW` detour.
    let Some(_not_nested) = AutoloadDebugReentryGuard::enter() else {
        return;
    };
    if !autoload_debug_log_enabled() {
        return;
    }
    // Run-length collapse at the writer, so no per-frame caller can grow the file unbounded. The
    // filter keys on the message family (`er_game_base::repeat::family_key` collapses digit runs to
    // `#`); a run is restated on a 1-3-10 schedule with its total. The note is written inline
    // because a recursive call would be dropped by the guard above.
    static AUTOLOAD_DEBUG_REPEATS: er_game_base::repeat::RepeatFilter =
        er_game_base::repeat::RepeatFilter::new();
    let message = std::fmt::format(args);
    let (repeat_note, write_message) = match AUTOLOAD_DEBUG_REPEATS.observe(&message) {
        er_game_base::repeat::Verdict::Emit { note } => (note, true),
        er_game_base::repeat::Verdict::Note(note) => (Some(note), false),
        er_game_base::repeat::Verdict::Suppress => return,
    };
    use std::io::Write;
    // One persistent handle (open+truncate+header once): a per-call open/close costs frame rate
    // during loads, when the DLL logs heavily.
    static LOG: std::sync::Mutex<Option<std::fs::File>> = std::sync::Mutex::new(None);
    // Serializes the one truncating open so `LOG` is never held across file I/O and two threads can
    // never both truncate the file. Taken only after `LOG` was found empty.
    static LOG_OPEN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let prefix = log_line_prefix();
    let write_through_open_handle = || -> bool {
        let mut guard = LOG.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match guard.as_mut() {
            Some(file) => {
                if let Some(note) = repeat_note.as_deref() {
                    let _ = writeln!(file, "{prefix} {note}");
                }
                if write_message {
                    let _ = writeln!(file, "{prefix} {message}");
                }
                true
            }
            None => false,
        }
    };
    if write_through_open_handle() {
        return;
    }
    // No file I/O under `LOG`: the open re-enters the `CreateFileW` detour, which takes the
    // save-destination redirect lock during an armed commit (a lock-order inversion otherwise).
    let _opening = LOG_OPEN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // Another thread may have opened the log while this one waited for the gate.
    if write_through_open_handle() {
        return;
    }
    // Truncate once per process; the previous run survives as `.log.prev`. Safe under `LOG_OPEN`:
    // `begin_fresh_run` never holds its registry lock across file I/O, and this thread's guard
    // turns the rename's trip through the `CreateFileW` detour into a no-op. Covered by
    // `scripts/check-fresh-run-logs.py`.
    let path = autoload_debug_log_path();
    let Some(mut file) = er_game_base::log::open_fresh_run_append(&path) else {
        // Deliberately not latched: a directory that is not writable yet may be later, and the next
        // line retries. Nothing is published, so no reader sees a half-opened log.
        return;
    };
    write_log_header(&mut file, &path);
    if let Some(note) = repeat_note.as_deref() {
        let _ = writeln!(file, "{prefix} {note}");
    }
    if write_message {
        let _ = writeln!(file, "{prefix} {message}");
    }
    *LOG.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(file);
}

/// Run-length filter for the save-picker mode decision. Separate from the Continue trace's
/// filter so neither can silence the other's family.
static SAVE_PICKER_MODE_REPEATS: er_game_base::repeat::RepeatFilter =
    er_game_base::repeat::RepeatFilter::new();

/// Record the save-picker flavour decision on change, with an occurrence count.
///
/// `save_picker_seamless_mode_after_settle` re-derives this from the live ERSC module latch on
/// every call, from hot paths such as `active_default_save_file_names()`.
pub(crate) fn log_save_picker_mode(seamless: bool, reason: &str) {
    let message = format!(
        "save-override: save-picker mode from ERSC module latch seamless={seamless} reason={reason}"
    );
    let (note, write_message) = match SAVE_PICKER_MODE_REPEATS.observe(&message) {
        er_game_base::repeat::Verdict::Emit { note } => (note, true),
        er_game_base::repeat::Verdict::Note(note) => (Some(note), false),
        er_game_base::repeat::Verdict::Suppress => return,
    };
    if let Some(note) = note {
        append_autoload_debug(format_args!("{note}"));
    }
    if write_message {
        append_autoload_debug(format_args!("{message}"));
    }
}

#[cfg(test)]
mod autoload_debug_log_tests {
    use super::*;

    /// The drop counter and the thread-local flag are process-global, so these tests take turns.
    static AUTOLOAD_DEBUG_GUARD_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn serialize() -> std::sync::MutexGuard<'static, ()> {
        AUTOLOAD_DEBUG_GUARD_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn nested_drops() -> usize {
        AUTOLOAD_DEBUG_REENTRANT_DROPS.load(Ordering::SeqCst)
    }

    /// One entry per thread at a time, and the flag clears when the guard dies.
    #[test]
    fn a_second_entry_on_the_same_thread_is_refused_until_the_first_is_dropped() {
        let _serialized = serialize();
        let before = nested_drops();
        let outer = AutoloadDebugReentryGuard::enter().expect("a fresh thread is not nested");
        assert!(AutoloadDebugReentryGuard::enter().is_none());
        assert_eq!(nested_drops(), before + 1);
        drop(outer);
        assert!(AutoloadDebugReentryGuard::enter().is_some());
        assert_eq!(nested_drops(), before + 1);
    }

    /// Per thread: the task thread, save worker and hook installer log concurrently.
    #[test]
    fn the_guard_is_per_thread_not_per_process() {
        let _serialized = serialize();
        let outer = AutoloadDebugReentryGuard::enter().expect("a fresh thread is not nested");
        let other_thread_entered =
            std::thread::spawn(|| AutoloadDebugReentryGuard::enter().is_some())
                .join()
                .expect("thread joins");
        assert!(other_thread_entered);
        drop(outer);
    }

    /// A line arriving from inside the logger (the `CreateFileW` detour re-entering it) returns
    /// before reaching the marker gate's `OnceLock` or the log `Mutex`.
    #[test]
    fn append_autoload_debug_drops_a_line_that_arrives_from_inside_itself() {
        let _serialized = serialize();
        let before = nested_drops();
        let outer = AutoloadDebugReentryGuard::enter().expect("stand in for the outer log call");
        append_autoload_debug(format_args!("nested line from inside the logger"));
        assert_eq!(nested_drops(), before + 1);
        drop(outer);
    }
}

/// Epoch for the load-timeline `ms=` field, set by the first `timeline_event` call (T0: the first
/// frame the title is parked at state 10).
static TIMELINE_EPOCH: Mutex<Option<Instant>> = Mutex::new(None);

/// Emit a frame-stamped load-timeline marker so one parser handles both a native-menu load
/// (observe mode) and a DLL-driven load (own-stepper). Format (greppable, single regex):
///   `EVENT <name> frame=<n> ms=<elapsed-from-T0> <fields>`
/// `frame` is the monotonic per-frame `game_task_ticks`; `ms` is wall-clock from the first
/// event. Edge-triggering (fire each marker once) is the caller's responsibility.
pub(crate) fn timeline_event(name: &str, frame: u64, fields: std::fmt::Arguments<'_>) {
    let ms = {
        let mut guard = match TIMELINE_EPOCH.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let epoch = guard.get_or_insert_with(Instant::now);
        epoch.elapsed().as_millis()
    };
    append_autoload_debug(format_args!("EVENT {name} frame={frame} ms={ms} {fields}"));
}

// ENV-gate RATIONALE: ER_QUICKLOAD_TRACE_CONTINUE_PATH is an explicit diagnostic/runtime probe switch; default behavior remains off unless the operator intentionally stages the gate.
pub(crate) fn continue_trace_log_path() -> PathBuf {
    std::env::var("ER_QUICKLOAD_TRACE_CONTINUE_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            game_directory_path()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("er-quickload-continue-trace.log")
        })
}

pub(crate) fn game_directory_path() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(PathBuf::from))
}

/// Run-length filter over the whole Continue trace, keyed by the message's own family (first two
/// tokens, digit runs collapsed), so call sites pass no key.
static CONTINUE_TRACE_REPEATS: er_game_base::repeat::RepeatFilter =
    er_game_base::repeat::RepeatFilter::new();

/// Fresh per process: one Continue trace per run.
///
/// Verbatim repeats are collapsed here, at the writer, because several hooks sit on polled game
/// paths (e.g. `save_dispatch_combined`, entered every frame with identical arguments) and the
/// trace is on in every product run (`trace_continue_enabled()` is `product_autoload_enabled()`).
/// No script parses this file's lines
/// (`scripts/er-user-session-watch.py` only polls its size).
pub(crate) fn append_continue_trace(args: std::fmt::Arguments<'_>) {
    let message = args.to_string();
    let (note, write_message) = match CONTINUE_TRACE_REPEATS.observe(&message) {
        er_game_base::repeat::Verdict::Emit { note } => (note, true),
        er_game_base::repeat::Verdict::Note(note) => (Some(note), false),
        er_game_base::repeat::Verdict::Suppress => return,
    };
    let path = continue_trace_log_path();
    if let Some(note) = note {
        er_game_base::log::append_line(&path, format_args!("{note}"));
    }
    if write_message {
        er_game_base::log::append_line(&path, format_args!("{message}"));
    }
}
