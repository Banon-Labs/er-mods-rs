// FP regeneration: every change of the local player's FP, with the FP-regen SpEffects live at
// that frame, to measure whether Starlight Shards and Lulling Branch tick together.
//
//   501290     Starlight Shards (goods 1290): changeMpPoint -2 every motionInterval 1 s for 60 s
//   20500910   Lulling Branch (goods 2000910): changeMpPoint -5 every 2 s for 60 s, cycling 20500911
//
// Both rows are spCategory 20, stateInfo 50 (`er-param-read.py SpEffectParam --row <id>`), and
// docs/er-mechanics/buffs.md R2 says two category-20 entries with different ids do not clash.
// This records what the game does with them: each `fp` event is one FP write seen at a frame
// tick, with the delta, the frame count since the previous change and the regen ids live then.
//
// Passive: no hook here changes what the game does. Addresses are 2.7.2.0, as combat-recorder.js
// (frame tick, WorldChrMan, main player, CSChrDataModule fp +0x148 / max +0x14c) and
// player-speffects.js (the SpEffect list walk, from `CS::ChrIns::HasSpecialEffectId` 0x1404fad30).
'use strict';

const game = Process.findModuleByName('eldenring.exe');
const va = (s) => game.base.add(ptr(s).sub(ptr('0x140000000')));

const FRAME_TICK = va('0x140773db0');
const WORLD_CHR_MAN = va('0x143d6d018');
const MAIN_PLAYER = 0x1e508;
const MODULES = 0x190;
const DATA_FP = 0x148;
const DATA_MAX_FP = 0x14c;
const CHR_INS_SPECIAL_EFFECT = 0x178;
const SPECIAL_EFFECT_HEAD = 0x08;
const ENTRY_ID = 0x08;
const ENTRY_NEXT = 0x30;
const WALK_LIMIT = 512;
const REGEN_IDS = new Set([501290, 20500910, 20500911]);

function emit(kind, fields) {
    send(Object.assign({ kind: kind, t: Date.now() }, fields));
}

function mainPlayer() {
    const wcm = WORLD_CHR_MAN.readPointer();
    if (wcm.isNull()) return null;
    const p = wcm.add(MAIN_PLAYER).readPointer();
    return p.isNull() ? null : p;
}

function regenIds(p) {
    const container = p.add(CHR_INS_SPECIAL_EFFECT).readPointer();
    if (container.isNull()) return [];
    let entry = container.add(SPECIAL_EFFECT_HEAD).readPointer();
    const ids = [];
    for (let i = 0; i < WALK_LIMIT && !entry.isNull(); i++) {
        const id = entry.add(ENTRY_ID).readS32();
        if (REGEN_IDS.has(id)) ids.push(id);
        entry = entry.add(ENTRY_NEXT).readPointer();
    }
    return ids.sort();
}

// One grant of both items on the first frame with a player, so any character can run the test:
// grant-duel-test-kit.js's path (`CS::EquipGameData::AddInventoryEquipByItemId`, 2.7.2.0 RVAs),
// each grant proven by the quantity read back.
const GAME_DATA_MAN_GLOBAL_RVA = 0x3d64fb8;
const PLAYER_GAME_DATA_OFFSET = 0x08;
const EQUIP_GAME_DATA_OFFSET = 0x2b0;
const ADD_INVENTORY_EQUIP_BY_ITEM_ID_RVA = 0x246840;
const GET_EQUIP_INVENTORY_DATA_RVA = 0x247b30;
const GET_QUANTITY_BY_ITEM_ID_RVA = 0x24c1b0;
const GOODS_CATEGORY = 0x40000000;
const GRANTS = [{ row: 1290, label: 'Starlight Shards' }, { row: 2000910, label: 'Lulling Branch' }];
const GRANT_TO = 10;

function grantItems() {
    const gameDataMan = game.base.add(GAME_DATA_MAN_GLOBAL_RVA).readPointer();
    if (gameDataMan.isNull()) return false;
    const playerGameData = gameDataMan.add(PLAYER_GAME_DATA_OFFSET).readPointer();
    if (playerGameData.isNull()) return false;
    const egd = playerGameData.add(EQUIP_GAME_DATA_OFFSET);
    const fn = (rva, ret, args) => new NativeFunction(game.base.add(rva), ret, args);
    const addInventory = fn(ADD_INVENTORY_EQUIP_BY_ITEM_ID_RVA, 'int', ['pointer', 'pointer', 'uint32', 'int', 'int']);
    const getInventory = fn(GET_EQUIP_INVENTORY_DATA_RVA, 'pointer', ['pointer']);
    const getQuantity = fn(GET_QUANTITY_BY_ITEM_ID_RVA, 'int', ['pointer', 'pointer']);
    const inventory = getInventory(egd);
    if (inventory.isNull()) return false;
    for (const item of GRANTS) {
        const cell = Memory.alloc(4);
        cell.writeS32(GOODS_CATEGORY + item.row);
        const before = getQuantity(inventory, cell);
        if (before < GRANT_TO) addInventory(egd, cell, GRANT_TO - before, 0, 0);
        emit('grant', { item: item.label, goods: item.row, before: before, after: getQuantity(inventory, cell) });
    }
    return true;
}

let frame = 0;
let last = null;
let granted = false;

Interceptor.attach(FRAME_TICK, {
    onEnter() {
        frame++;
        if (!granted) {
            granted = true;
            try {
                if (!grantItems()) granted = false;
            } catch (e) {
                emit('grant-error', { error: e.message });
            }
        }
        let p;
        try {
            p = mainPlayer();
            if (p === null) return;
            const d = p.add(MODULES).readPointer().readPointer();
            const fp = d.add(DATA_FP).readS32();
            const max = d.add(DATA_MAX_FP).readS32();
            const ids = regenIds(p);
            const key = ids.join(',');
            if (last === null) {
                emit('start', { fp: fp, max: max, regen: ids, frame: frame });
            } else if (fp !== last.fp || key !== last.key) {
                emit(fp !== last.fp ? 'fp' : 'regen', {
                    fp: fp, max: max, delta: fp - last.fp, frames: frame - last.frame,
                    ms: Date.now() - last.t, regen: ids, frame: frame,
                });
            }
            if (last === null || fp !== last.fp || key !== last.key) {
                last = { fp: fp, key: key, frame: frame, t: Date.now() };
            }
        } catch (e) {
            // A load screen frees the player between frames; the next tick reads again.
        }
    },
});

emit('ready', { frameTick: FRAME_TICK.toString() });
