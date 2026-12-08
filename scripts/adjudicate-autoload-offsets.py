"""The repo's hand-read owner tables for game-struct field offsets.

A data module: `scripts/check-singleton-field-offsets.py` imports `OWNERS` from it,
`scripts/attribute-field-offset-owners.py` imports `OWNERS` and `NAMED_WITNESS`, and
`scripts/find-dead-items.py` counts its mentions of repo constants as uses. Nothing runs it.

It used to also adjudicate each unknown-struct autoload offset as cleared, moved or still-unknown
across 1.16.2 and 1.17, from MSVC RTTI class pairs and cross-build function witnesses. That driver
read caches nothing in the tree writes any more (the RTTI pairing and witness scripts are gone
since the repo moved to native 2.7.2.0 rvas), so it was removed. The witness rows of
`scripts/check-object-field-offsets.py` are what measure an owned offset now.

An owner is a class, not a clearance. In a method of class `C`, `this` may point at anything
derived from `C`, so a field read through a shared base like `DLUT::DLReferenceCountObject` (422
derived classes) or `CS::MenuJob` (131) could belong to any of them; only a leaf's `this` is
unambiguous.
"""
from __future__ import annotations

# Owning object per repo constant, read out of the doc comment the RE was recorded in -- never
# inferred from the number, and never from a class name that merely appears nearby (the same file
# mentions `CSDlcImp` beside the `DLString` offsets).
#
#   "Class"            one named class. If it is a leaf, any route's evidence counts.
#   ("A", "B", ...)    the field belongs to a shared base, so several concrete classes are asked
#                      and they must agree; a lone witness is not a consensus.
#   None               deliberately not a game structure -- a Windows ABI struct cannot move in a
#                      game patch. Recorded so the reason survives instead of being rediscovered.
#   FILE_CAP_SUBCLASSES  expands to every concrete `*FileCap`; `FD4FileCap` itself has no vtable
#                      of its own, so its base fields are asked of its 71 subclasses at once.
FILE_CAP_SUBCLASSES = "@filecap-subclasses"

OWNERS: dict[str, object] = {
    # --- Scaleform::MemoryFile (leaf) ---------------------------------------------------------
    "SCALEFORM_MEMORY_FILE_DATA_OFFSET": "Scaleform::MemoryFile",
    "SCALEFORM_MEMORY_FILE_LEN_OFFSET": "Scaleform::MemoryFile",
    "SCALEFORM_MEMORY_FILE_CURSOR_OFFSET": "Scaleform::MemoryFile",
    "SCALEFORM_MEMORY_FILE_REFCOUNT_OFFSET": "Scaleform::MemoryFile",
    "SCALEFORM_MEMORY_FILE_NAME_OFFSET": "Scaleform::MemoryFile",
    "SCALEFORM_MEMORY_FILE_VALID_OFFSET": "Scaleform::MemoryFile",
    # --- title flow ---------------------------------------------------------------------------
    "TFC_NOT_RELEASE_FLAG_18C_OFFSET": "CS::TitleFlowContext",
    "TFC_REGULATION_VERSION_148_OFFSET": "CS::TitleFlowContext",
    "TFC_DISPATCH_STATE_14C_OFFSET": "CS::TitleFlowContext",
    "MSS_SAVE_SLOT_1200_OFFSET": "CS::CSMenuSystemSaveLoad",
    # `owner` in this repo's title prose is the CS::TitleStep object (its +0x48 is the title
    # state: 10 = MenuJobWait, 11 = Finish, 6 = in-world).
    "TITLE_OWNER_STATE_48_OFFSET": "CS::TitleStep",
    "TITLE_OWNER_INSTANCE_TABLE_10_OFFSET": "CS::TitleStep",
    "TITLE_OWNER_DIALOG_E0_OFFSET": "CS::TitleStep",
    "TITLE_OWNER_MENUJOB_SLOT_130_OFFSET": "CS::TitleStep",
    "TITLE_OWNER_MENUJOB_130_OFFSET": "CS::TitleStep",
    "DIALOG_PRESS_START_PROXY_B78_OFFSET": "CS::TitleTopDialog",
    "DIALOG_TFC_A38_OFFSET": "CS::TitleTopDialog",
    # --- steps --------------------------------------------------------------------------------
    "MOVEMAPSTEP_ADVANCE_GATE_LO_4B8_OFFSET": "CS::MoveMapStep",
    "MOVEMAPSTEP_ADVANCE_GATE_HI_4B9_OFFSET": "CS::MoveMapStep",
    "MOVEMAPSTEP_NEXT_STEP_4C_OFFSET": "CS::MoveMapStep",
    "MOVEMAPSTEP_DONE_FLAG_50_OFFSET": "CS::MoveMapStep",
    "MOVEMAPSTEP_HOLD_TIMER_270_OFFSET": "CS::MoveMapStep",
    "MOVEMAPSTEP_COUNTDOWN_100_OFFSET": "CS::MoveMapStep",
    "MOVEMAPSTEP_FINALIZE_REQ_248_OFFSET": "CS::MoveMapStep",
    "MOVEMAPSTEP_STATE_48_OFFSET": "CS::MoveMapStep",
    "MOVEMAPSTEP_STATE_48_RE_OFFSET": "CS::MoveMapStep",
    "MOVEMAPSTEP_FINISH_WARMUP_B0_OFFSET": "CS::MoveMapStep",
    "MOVEMAPSTEP_PAUSE_GAME_128_OFFSET": "CS::MoveMapStep",
    "MOVEMAPSTEP_TESTNETSTEP_WRAPPER_108_OFFSET": "CS::MoveMapStep",
    "INGAMESTEP_TARGET_COORD_100_OFFSET": "CS::InGameStep",
    "INGAMESTEP_RESMGR_250_OFFSET": "CS::InGameStep",
    "INGAMESTEP_MOVEMAP_CHILD_WRAPPER_E0_OFFSET": "CS::InGameStep",
    "INGAMESTEP_PHASE_D8_OFFSET": "CS::InGameStep",
    "INGAMESTEP_REQ_BLOCKID_100_OFFSET": "CS::InGameStep",
    # FD4StepTemplate force-state override fields: asked of two concrete step classes, since the
    # fields live in the shared step template rather than in either one.
    "INGAMESTEP_OVERRIDE_TRIGGER_OFFSET": ("CS::InGameStep", "CS::TitleStep"),
    "INGAMESTEP_OVERRIDE_GUARD_OFFSET": ("CS::InGameStep", "CS::TitleStep"),
    "INGAMESTEP_OVERRIDE_TARGET_OFFSET": ("CS::InGameStep", "CS::TitleStep"),
    # 0x48: the step-template constructor (1.16.2 0x140dec6d0 / 1.17 0x140dee4d0, 57/57 aligned)
    # zeroes currentState+requestedState as one qword at +0x48 in both builds and never touches
    # 0x40, which holds FD4ComponentAttachSystem_Step::allocator. Pinned in
    # scripts/check-object-field-offsets.py.
    "CS_SYSTEM_STEP_CURRENT_STATE_OFFSET": "CS::CSSystemStep",  # 0x48 cleared
    # The same field under the boot-progress crate's local alias, a straight
    # `= er_game_base::rva::CS_SYSTEM_STEP_CURRENT_STATE_OFFSET` whose doc comment names
    # `CS::CSSystemStep`. The ratchet keys on (name, file, value), so it is attributed by name.
    "BOOT_SYS_STEP_STATE_OFFSET": "CS::CSSystemStep",
    # --- menus --------------------------------------------------------------------------------
    "GRID_CONTROL_VIEW_COL_BASE_OFFSET": "CS::GridControl",
    "GRID_CONTROL_VIEW_ROW_BASE_OFFSET": "CS::GridControl",
    "MENU_ITEM_LIST_CURSOR_FIELD_OFFSET": "CS::GridControl",
    "GRID_CONTROL_ITEM_COUNT_OFFSET": "CS::GridControl",
    "GRID_CONTROL_COLUMNS_OFFSET": "CS::GridControl",
    "GRID_CONTROL_ROWS_OFFSET": "CS::GridControl",
    "GRID_CONTROL_COLS_D8_OFFSET": "CS::GridControl",
    "GRID_CONTROL_ROWS_DC_OFFSET": "CS::GridControl",
    "MSGBOX_BUTTON_COUNT_25E8_OFFSET": "CS::SaveRetryDialog",
    "MSGBOX_FADE_CURRENT_1278_OFFSET": "CS::SaveRetryDialog",
    "MSGBOX_CLOSING_LATCH_3B0_OFFSET": "CS::SaveRetryDialog",
    "MSGBOX_JOB_RESULT_STATE_1E8_OFFSET": "CS::SaveRetryDialog",
    "MENU_JOB_REFCOUNT_8_OFFSET": "CS::MenuJob",
    "MENU_JOB_REFCOUNT_08_OFFSET": "CS::MenuJob",
    "MENUJOB_BUILT_FLAG_68_OFFSET": "CS::MenuJob",
    "MENUJOB_INNER_SEQ_70_OFFSET": "CS::MenuJob",
    "MENUJOB_CURRENT_JOB_INDEX_10_OFFSET": "CS::FixOrderJobSequence",
    "EDIT_PROPERTY_CONTROLLER_OFFSET": "CS::EditProperty",
    "EDIT_PROPERTY_LABEL_OFFSET": "CS::EditProperty",
    "CSSCALEFORMVALUE_DATATYPE_20_OFFSET": "CS::CSScaleformValue",
    "PROFILE_ROW_MODEL_PLAYER_NAME_MENUSTRING_50_OFFSET": "CS::MenuSaveDataSummary",
    "PROFILE_ROW_MODEL_LEVEL_88_OFFSET": "CS::MenuSaveDataSummary",
    "PROFILE_ROW_MODEL_LOCATION_MENUSTRING_90_OFFSET": "CS::MenuSaveDataSummary",
    "PROFILE_ROW_MODEL_PLAY_TIME_MENUSTRING_C8_OFFSET": "CS::MenuSaveDataSummary",
    "PROFILE_ROW_MODEL_SLOT_08_OFFSET": "CS::MenuSaveDataSummary",
    # --- portrait / render --------------------------------------------------------------------
    "PROFILE_CAM_TARGET_OFFSET": "CS::CSMenuProfModelRend",
    "PROFILE_CAM_TARGET_W_OFFSET": "CS::CSMenuProfModelRend",
    "PROFILE_CAM_DISTANCE_OFFSET": "CS::CSMenuProfModelRend",
    "PROFILE_CAM_YAW_OFFSET": "CS::CSMenuProfModelRend",
    "PROFILE_CAM_PITCH_OFFSET": "CS::CSMenuProfModelRend",
    "PROFILE_CAM_VIEW_MATRIX_OFFSET": "CS::CSMenuProfModelRend",
    "PROFILE_CAM_FOV_OFFSET": "CS::CSMenuProfModelRend",
    "PROFILE_RENDERER_CHR_ASM_LIVE_OFFSET": "CS::CSMenuProfModelRend",
    "PROFILE_RENDERER_ENV_REGION_OFFSET": "CS::CSMenuProfModelRend",
    "PROFILE_RENDERER_MODEL_INS_OFFSET": "CS::CSMenuProfModelRend",
    "PROFILE_RENDERER_MODEL_MATRIX_OFFSET": "CS::CSMenuProfModelRend",
    "PROFILE_LOOKAT_ANIM_LOCATION_OFFSET": "CS::CSMenuProfModelRend",
    "TITLE_CUSTOM_COVER_PROFILE_RENDERER_OFFSCREEN_REND_OFFSET": "CS::CSMenuAsmModelRend",
    "TITLE_CUSTOM_COVER_TEX_RESCAP_GX_TEXTURE_OFFSET": "CS::TexResCap",
    "GX_TEXTURE_GPU_RESOURCE_OFFSET": "CS::CSGxTexture",
    "GX_TEXTURE_REFCOUNT_OFFSET": "CS::CSGxTexture",
    "KNOWLEDGE_TIP_TITLE_HANDLE_OFFSET": "CS::KnowledgeLoadingScreen",
    "KNOWLEDGE_TIP_BODY_HANDLE_OFFSET": "CS::KnowledgeLoadingScreen",
    "LOADING_SCREEN_DATA_OFFSET": ("CS::LoadingScreen", "CS::KnowledgeLoadingScreen"),
    "LOADING_SCREEN_FINISH_SENT_OFFSET": ("CS::LoadingScreen", "CS::KnowledgeLoadingScreen"),
    "LOADING_SCREEN_GAUGE_COMPONENT_OFFSET": ("CS::LoadingScreen", "CS::KnowledgeLoadingScreen"),
    "LOADING_SCREEN_GAUGE_ENABLED_OFFSET": ("CS::LoadingScreen", "CS::KnowledgeLoadingScreen"),
    # --- world / resources / saves ------------------------------------------------------------
    "FILECAP_LOAD_PROCESS_78_OFFSET": FILE_CAP_SUBCLASSES,
    "FILECAP_STATUS_88_OFFSET": FILE_CAP_SUBCLASSES,
    "WORLDBLOCKRES_FILECAP_40_OFFSET": "CS::WorldBlockRes",
    "WORLDBLOCKRES_FILECAP2_48_OFFSET": "CS::WorldBlockRes",
    "WBR_PHASE_35_OFFSET": "CS::WorldBlockRes",
    "CSGAITEM_INS_TABLE_OFFSET": "CS::CSGaitemImp",
    "CSGAITEM_ENTRIES_OFFSET": "CS::CSGaitemImp",
    "CSGAITEM_FREE_QUEUE_HEAD_OFFSET": "CS::CSGaitemImp",
    "CSGAITEM_FREE_QUEUE_END_OFFSET": "CS::CSGaitemImp",
    "EQUIP_GAME_DATA_MAGIC_OFFSET": "CS::EquipGameData",
    "HKA_SKELETON_BONES_SIZE_OFFSET": "hkaSkeleton",
    "CHRCTRL_LUA_EVENT_FLAGS_E8_OFFSET": "CS::ChrCtrl",
    "CSREMO_REMOMAN_08_OFFSET": "CS::CSRemoImp",
    "CSREMOMAN_PENDING_D0_OFFSET": "CS::CSRemoMan",
    "SL_JOB_RESULT_INFO_OFFSET": "SaveLoad2::SLSaveSession",
    "FD4_IO_WORKER_NOACCEPT_19_OFFSET": "SaveLoad2::SLSystemImpl",
    "SHOW_PROGRESS_TYPE_OFFSET": "ShowProgressJob",
    # --- identified by RTTI from a VTABLE the REPO itself records ------------------------------
    # `MOVIE_VTABLE_RVA = 0x2bfe088` sits beside `MOVIE_HWND_OFFSET` in the same doc block, and
    # `vtable[-1] -> COL -> TypeDescriptor` names that vtable `CS::CSWindowImp`. So the object is
    # not a guess: the repo recorded its vtable and RTTI reads the class name off it.
    "MOVIE_HWND_OFFSET": "CS::CSWindowImp",
    "CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET": "CS::CSMenuData",
    "CS_MENU_DATA_ENDING_FLAG_5E_OFFSET": "CS::CSMenuData",
    "OPTIONSETTING_COMPOSITE_CURRENT_PANE_OFFSET": "CS::CompositeOptionSettingDialog",
    "OPTIONSETTING_COMPOSITE_PANE_CACHE_OFFSET": "CS::CompositeOptionSettingDialog",
    "OPTIONSETTING_TAB_VIEW_SELECTED_INDEX_OFFSET":
        "CS::OptionSettingTopDialog::_SettingTabControl",
    "PROFILE_LOAD_DIALOG_ITEM_LIST_OFFSET": "CS::ProfileLoadDialog",
    # Applied to `game_man` at the use site (`product_autoload_gates.rs:755`); the identical pair in
    # `constants_return_title.rs` is spelled `GAME_MAN_*` and is typed for that reason alone.
    "IS_IN_ONLINE_MODE_BC8_OFFSET": "CS::GameMan",
    "SERVER_CONNECTION_ENABLED_BC9_OFFSET": "CS::GameMan",
    "GAME_MAN_IS_IN_ONLINE_MODE_BC8_OFFSET": "CS::GameMan",
    "GAME_MAN_SERVER_CONNECTION_ENABLED_BC9_OFFSET": "CS::GameMan",
    # Owner named by Ghidra's own decompilation of the two functions that read it, which spell it
    # `(GLOBAL_GameMan->field479_0xdd0).string.length` -- 0xdf0 is the length member of the
    # `DLString<wchar_t>` inside the `FD4FilePathBase` at GameMan+0xdd0. Deliberately absent from
    # the witnesses table below: `GameMan::GameMan` reaches the whole 0xdd0..0xe08 region through
    # `lea rdi,[rsi+0xdd0]` and never writes 0xdf0 through `this`, so a displacement census keyed
    # on the ctor's base register finds nothing and a witness row here would fail, not confirm.
    "GAME_MAN_FILE_PATH_STRING_LEN_DF0_OFFSET": "CS::GameMan",
    # --- 2026-08-31 unattributed-owner sweep --------------------------------------------------
    # Owners read from each constant's doc comment at its definition site; every class below is
    # RTTI-paired in both images, and the verdict beside it is what the cross-build witness
    # returned for that (class, offset). Still-unknown is an attribution, not a clearance.
    #
    # CS::CSMenuProfModelRend (vtable 0x142b80128 / 0x142b831d8). portrait_camera.rs states it
    # outright: "All offsets are BYTE offsets from the renderer (CSMenuProfModelRend) base."
    "PROFILE_RENDERER_FACEDATA_OBJ_OFFSET": "CS::CSMenuProfModelRend",  # 0x788 cleared
    "PROFILE_CAM_PERSCAM_OFFSET": "CS::CSMenuProfModelRend",  # 0x9d0 cleared (ctor 64/64 aligned)
    "PROFILE_CAM_ASPECT_OFFSET": "CS::CSMenuProfModelRend",  # 0xa24 cleared (same ctor)
    "PROFILE_RENDERER_MARKED_DELETE_OFFSET": "CS::CSMenuProfModelRend",  # 0x756 still-unknown
    "PROFILE_RENDERER_MODEL_INS_OFFSET": "CS::CSMenuProfModelRend",  # 0x778 still-unknown
    "PROFILE_ANIM_HANDLE_OFFSET": "CS::CSMenuProfModelRend",  # 0x96c still-unknown
    "TITLE_CUSTOM_COVER_PROFILE_RENDERER_TEX_INDEX_OFFSET": "CS::CSMenuProfModelRend",  # 0x9a8
    # FD4::FD4PadDevice / FD4::FD4PadManager, not CS::CSInGamePad. The array's only writer
    # (1.16.2 0x1426634a0, `mov byte [rcx+rdx*2+0x88],1`, bound `cmp eax,0x50` on id-1000) is
    # called from exactly four sites (0x140240e70, 0x140241130, 0x140e321b0, 0x140e32470) and
    # every one of them computes `rcx` as `*(manager + 0x18 + dev*8)`
    # = `FD4PadManager::padDevices[dev]`. `FD4PadManager::Init` fills that array with
    # `HeapAlloc(0x3c0)` + `FD4PadDevice::FD4PadDevice` + `FD4PadDevice::vftable`. The CSInGamePad
    # is one indirection away: it holds the device at its own +0x10 (Ghidra's type name
    # `CSInGamePad0x10` records exactly that). Both 1.17 values are frozen in
    # scripts/check-object-field-offsets.py.
    "VK_ARRAY_88_OFFSET": "FD4::FD4PadDevice",  # 0x88 cleared (writer 7/7 aligned; ctor 168/168)
    "PAD_MGR_DEVICES_18_OFFSET": "FD4::FD4PadManager",  # 0x18 cleared (builder A 195/195 aligned)
    "PAD_DEVICES_COUNT_40_OFFSET": "FD4::FD4PadManager",  # 0x40 cleared (same alignment)
    # `FD4PadDevice`'s own `DLFixedVector<DLUID::device*,4>` -- entries at +0x10, count at +0x38 --
    # filled by `FD4::FD4PadDevice::FD4PadDevice` (1.16.2 0x142663880) from the input manager's
    # device factory for types 3..6, with its own `if (4 < count + 1) DLPanic("out of memory")`.
    # Added 2026-08-31 to replace `FD4PADDEVICE_CONCRETE_OFFSET` (+0x8), which the same constructor
    # fills from the factory with type 7 = a `DLUID::VirtualMultiDevice` of 0x7f8 bytes -- the wrong
    # class for the analog-stick fields at +0x89c/+0x8a0, and 172 bytes too short for them.
    "FD4PADDEVICE_DEVICES_OFFSET": "FD4::FD4PadDevice",
    "FD4PADDEVICE_DEVICE_COUNT_OFFSET": "FD4::FD4PadDevice",
    # CS::PropertyNewButtonController -- named in full in the constant's own doc comment,
    # including the allocation size and the constructor that writes the field.
    "PROPERTY_NEW_BUTTON_CONTROLLER_ACTION_STORAGE_OFFSET": "CS::PropertyNewButtonController",
    "PROPERTY_NEW_BUTTON_CONTROLLER_ACTION_OBJECT_OFFSET": "CS::PropertyNewButtonController",
    # CS::CSPopupMenu -> currentTopMenuJob at +0xb0. Both spellings of the same field.
    "CSPOPUP_TOP_JOB_B0_OFFSET": "CS::CSPopupMenu",  # 0xb0 cleared
    "CS_POPUP_CURRENT_TOP_JOB_B0_OFFSET": "CS::CSPopupMenu",  # 0xb0 cleared
    # CS::MenuWindow -- the cached menu id (`field246_0x180`), 0xffff being its unmapped sentinel.
    "MENU_WINDOW_MENU_ID_OFFSET": "CS::MenuWindow",  # 0x180 cleared
    "TOP_WINDOW_MENU_ID_180_OFFSET": "CS::MenuWindow",  # 0x180 cleared
    "MENU_WINDOW_JOB_OWNING_WINDOW_OFFSET": "CS::MenuWindowJob",  # 0x130 cleared
    "TITLE_LOGO_BACK_VIEW_PARTS_AA8_OFFSET": "CS::TitleTopDialog",  # 0xaa8 cleared
    "OPTIONSETTING_COMPOSITE_OFFSET": "CS::OptionSettingTopDialog",  # 0x1768 cleared
    "OPTIONSETTING_TAB_CONTROL_OFFSET": "CS::OptionSettingTopDialog",  # 0x1870 still-unknown
    "OPTIONSETTING_TAB_CONTROL_1870_OFFSET": "CS::OptionSettingTopDialog",  # 0x1870 still-unknown
    "IN_GAME_STEP_STAY_WRAPPER_B8_OFFSET": "CS::InGameStep",  # 0xb8 cleared
    "MSGBOX_FADE_TARGET_2300_OFFSET": "CS::SaveRetryDialog",  # 0x2300 cleared, like its 0x1278 pair
    "MSGBOX_BUILDER_BUTTON_COUNT_OFFSET": "CS::MessageBoxBuilder",  # 0x10f0 cleared
    "MSGBOX_BUILDER_DEFAULT_INDEX_OFFSET": "CS::MessageBoxBuilder",  # 0x28 still-unknown
    # The world-map pin rows er-invasion-warp injects. `ROW_ID_OFFSET`'s own doc comment names
    # the class ("Row field +0x08 -- CS::WorldMapPinDataBase's per-row id"), and the surrounding
    # block states the container ("Offsets into CS::WorldMapViewModel for the pin-row list").
    "ROW_ID_OFFSET": "CS::WorldMapPinDataBase",  # 0x8   cleared
    "ROW_ENTITY_ID_OFFSET": "CS::WorldMapPinDataBase",  # 0x50  cleared
    "ROW_LAYER_MASK_OFFSET": "CS::WorldMapPinDataBase",  # 0x60  cleared
    "ROW_PARAM_POINTER_OFFSET": "CS::WorldMapPinDataBase",  # 0x240 still-unknown
    "ROW_ICON_ID_OFFSET": "CS::WorldMapPinDataBase",  # 0x248 still-unknown
    "PIN_LIST_VFTABLE_OFFSET": "CS::WorldMapViewModel",  # 0x2d8 cleared
    "PIN_LIST_ALLOCATOR_OFFSET": "CS::WorldMapViewModel",  # 0x2e0 still-unknown
    "PIN_VECTOR_OFFSET": "CS::WorldMapViewModel",  # 0x2e0 still-unknown
    "PIN_LIST_BEGIN_OFFSET": "CS::WorldMapViewModel",  # 0x2e8 still-unknown
    "PIN_LIST_END_OFFSET": "CS::WorldMapViewModel",  # 0x2f0 still-unknown
    "PIN_LIST_CAPACITY_OFFSET": "CS::WorldMapViewModel",  # 0x2f8 still-unknown
    "AREA_CONVERTERS_OFFSET": "CS::WorldMapViewModel",  # 0xf8  cleared
    "AREA_CONVERTER_COUNT_OFFSET": "CS::WorldMapViewModel",  # 0x280 still-unknown
    "MOVEMAPLISTSTEP_GATE_B8_OFFSET": "CS::CSMoveMapListStep",  # 0xb8  cleared
    "MOVEMAPLISTSTEP_LOADLIST_2C0_OFFSET": "CS::CSMoveMapListStep",  # 0x2c0 still-unknown
    # --- Not game structures: ABI structs fixed outside FromSoft's object layout --------------
    "U16STRING_ALLOC_OFFSET": None,
    "U16STRING_DATA_OFFSET": None,
    "U16STRING_SIZE_OFFSET": None,
    "U16STRING_CAP_OFFSET": None,
    "XINPUT_GAMEPAD_OFFSET": None,
    "XINPUT_PACKET_OFFSET": None,
    "WBUTTONS_OFFSET_IN_GAMEPAD": None,
    "XINPUT_THUMB_LY_OFFSET_IN_GAMEPAD": None,
    "XINPUT_THUMB_LX_OFFSET_IN_GAMEPAD": None,
    "XINPUT_BUTTONS_OFFSET_IN_GAMEPAD": None,
    "CAPS_TYPE_OFFSET": None,
    "CAPS_SUBTYPE_OFFSET": None,
    # Added 2026-08-31, each read at its definition site before being recorded here.
    "DEVMODEW_PELS_WIDTH_OFFSET": None,
    "DEVMODEW_PELS_HEIGHT_OFFSET": None,
    "DATA_DIRECTORY_OFFSET_PE32": None,
    "DATA_DIRECTORY_OFFSET_PE64": None,
    "OPTIONAL_HEADER_OFFSET": None,
    "COFF_OPTIONAL_HEADER_SIZE_FIELD": None,
}

NON_GAME_STRUCT_REASONS = {
    "U16STRING_ALLOC_OFFSET": "MSVC basic_string<char16_t> with a stateful allocator; SAVE_DIR_BUILDER ABI, not a game object",
    "U16STRING_DATA_OFFSET": "MSVC basic_string<char16_t> with a stateful allocator; SAVE_DIR_BUILDER ABI, not a game object",
    "U16STRING_SIZE_OFFSET": "MSVC basic_string<char16_t> with a stateful allocator; SAVE_DIR_BUILDER ABI, not a game object",
    "U16STRING_CAP_OFFSET": "MSVC basic_string<char16_t> with a stateful allocator; SAVE_DIR_BUILDER ABI, not a game object",
    "XINPUT_GAMEPAD_OFFSET": "Windows XInput ABI struct",
    "XINPUT_PACKET_OFFSET": "Windows XInput ABI struct",
    "WBUTTONS_OFFSET_IN_GAMEPAD": "Windows XInput ABI struct",
    "XINPUT_THUMB_LY_OFFSET_IN_GAMEPAD": "Windows XInput ABI struct",
    "XINPUT_THUMB_LX_OFFSET_IN_GAMEPAD": "Windows XInput ABI struct",
    "XINPUT_BUTTONS_OFFSET_IN_GAMEPAD": "Windows XInput ABI struct",
    "CAPS_TYPE_OFFSET": "Windows XInput ABI struct (XINPUT_CAPABILITIES.Type)",
    "CAPS_SUBTYPE_OFFSET": "Windows XInput ABI struct (XINPUT_CAPABILITIES.SubType)",
    "DEVMODEW_PELS_WIDTH_OFFSET": "Win32 DEVMODEW display ABI struct",
    "DEVMODEW_PELS_HEIGHT_OFFSET": "Win32 DEVMODEW display ABI struct",
    "DATA_DIRECTORY_OFFSET_PE32": "PE32 optional header, fixed by the PE/COFF spec",
    "DATA_DIRECTORY_OFFSET_PE64": "PE32+ optional header, fixed by the PE/COFF spec",
    "OPTIONAL_HEADER_OFFSET": "PE/COFF header, fixed by the PE/COFF spec",
    "COFF_OPTIONAL_HEADER_SIZE_FIELD": "PE/COFF header, fixed by the PE/COFF spec",
}

# Constants whose owning object has no vtable of its own, adjudicated instead against one named
# consumer function: `constant -> (witness label prefix, base register)`, measured by a cross-build
# witness, never quoted from notes. The object identity here rests on the repo's own RE
# (recorded in the doc comment beside the constant) rather than on RTTI, which is weaker -- so
# these are reported as cleared-by-named-witness, not as cleared, and the witness is printed with them.
NAMED_WITNESS: dict[str, tuple[str, str]] = {
    # Ghidra 1.16.2 decompiles FUN_14073bc10 as `(longlong param_1, uint param_2)` reading
    # param_1+0xd0/0xd8/0xdc and writing `*(uint *)(param_1 + 0xd4) = index` -- one object, and
    # `CS::GridControl`'s own virtual methods hold that same 0xd0/0xd8/0xdc triple, which is what
    # ties the anonymous `param_1` to the named class.
    "MENU_ITEM_LIST_CURSOR_FIELD_OFFSET": ("0x14073bc10", "rbx"),
    # The OptionSetting tab control stores its real selected visual tab in the same GridControl
    # selected-index field as menu item lists; the surrounding OptionSetting object is not the
    # owner of the +0xd4 field.
    "OPTIONSETTING_TAB_VIEW_SELECTED_INDEX_OFFSET": ("0x14073bc10", "rbx"),
    "SYNTHETIC_STEP_STATE_OFFSET": ("0x140b0a980", "rcx"),
    # The 0x70-byte SoftwareKeyboard path validator this repo builds on its own stack and hands to
    # the game's init: `this` is that buffer, so its own initialiser is the exact witness.
    "SOFTWARE_KEYBOARD_VALIDATOR_FLAGS_68_OFFSET": ("0x140e70920", "rbx"),
    "SOFTWARE_KEYBOARD_VALIDATOR_MAX_6C_OFFSET": ("0x140e70920", "rbx"),
    "SOFTWARE_KEYBOARD_VALIDATOR_MAX_60_OFFSET": ("0x140e70920", "rbx"),
    # The orbit-camera setup walks the whole camera block on one base register, so all seven cam
    # fields are witnessed together in a single object -- and the view-matrix builder independently
    # walks the target Vec3 (0x9b4/0x9b8/0x9bc), which is what identifies the block.
    "PROFILE_CAM_TARGET_OFFSET": ("0x140bbe0a0", "rbx"),
    "PROFILE_CAM_TARGET_W_OFFSET": ("0x140bbe0a0", "rbx"),
    "PROFILE_CAM_DISTANCE_OFFSET": ("0x140bbe0a0", "rbx"),
    "PROFILE_CAM_YAW_OFFSET": ("0x140bbe0a0", "rbx"),
    "PROFILE_CAM_PITCH_OFFSET": ("0x140bbe0a0", "rbx"),
    "PROFILE_CAM_VIEW_MATRIX_OFFSET": ("0x140bbe0a0", "rbx"),
    "PROFILE_CAM_FOV_OFFSET": ("0x140bbe0a0", "rbx"),
    "PROFILE_OFFSCREEN_SIZE_SUPERSAMPLE_FLAG_OFFSET": ("0x140bbedf0", "rsi"),
    # Leaf/no-vtable objects and singleton-backed fields from the residual 1.17 blind-spot issue.
    "DLUID_INPUT_ACTIVE_FLAG_OFFSET": ("0x141f6bad0", "rax"),
    "PAD_STICK_LX_OFFSET": ("0x141f6bc74", "rdi"),
    "PAD_STICK_LY_OFFSET": ("0x141f6bc74", "rdi"),
    "INPUTMGR_BITMAP_90_OFFSET": ("0x140745570", "rdx"),
    "PAB_JOB_PRESS_COUNT_1E8_OFFSET": ("0x1407ad1c0", "rax"),
    "MOUNT_GUARD_DESC_ID_OFFSET": ("0x14082d5b0", "rdx"),
    "MOUNT_GUARD_DESC_BITS_OFFSET": ("0x14082d5b0", "rdx"),
    "POSEHOLDER_IS_UPDATED_OFFSET": ("0x140b49c70", "r12"),
    "IS_IN_ONLINE_MODE_BC8_OFFSET": ("0x14067a030", "rax"),
    "SERVER_CONNECTION_ENABLED_BC9_OFFSET": ("0x14067a190", "rax"),
    "GAME_MAN_IS_IN_ONLINE_MODE_BC8_OFFSET": ("0x14067a030", "rax"),
    "GAME_MAN_SERVER_CONNECTION_ENABLED_BC9_OFFSET": ("0x14067a190", "rax"),
    # The gate the repo's own after-original detour writes. `rbx` is the MoveMapStep `this` and
    # carries 0xf0 ... 0x4ba unchanged; 1.17 only inserts two instructions into this function.
    "MOVEMAPSTEP_ADVANCE_GATE_LO_4B8_OFFSET": ("0x140af7cf0", "rbx"),
    "MOVEMAPSTEP_ADVANCE_GATE_HI_4B9_OFFSET": ("0x140af7cf0", "rbx"),
    "MOVEMAPSTEP_HOLD_TIMER_270_OFFSET": ("0x140af7cf0", "rbx"),
    "MOVEMAPSTEP_FINALIZE_REQ_248_OFFSET": ("0x140af7cf0", "rbx"),
    "MOVEMAPSTEP_COUNTDOWN_100_OFFSET": ("0x140af7cf0", "rbx"),
    "MOVEMAPSTEP_PAUSE_GAME_128_OFFSET": ("0x140af7cf0", "rbx"),
}
