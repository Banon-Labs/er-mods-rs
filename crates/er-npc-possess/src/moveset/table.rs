//! The shipped moveset table: what each creature can be made to do, decided offline.
//!
//! # Why offline
//!
//! `CSChrEventModule::requestAnimationId` formats `W_Event%04d` for the behaviour world, and if no
//! `hkbStateMachine::TransitionInfo` consumes that event id the call returns cleanly and does
//! nothing, so a runtime try cannot tell a wrong animation from a working one.
//! `scripts/er-moveset-table-gen.py` walks every unpacked `<chr>.behbnd.dcx`, keeps the ids a
//! transition consumes whose target state has a clip (the median creature declares 1366 event
//! names and can fire 580), and resolves which spelling reaches each id per creature (see
//! [`Prefix`]).
//!
//! The file holds only integers (chr id, animation ids, bucket, rank, reach band, prefix, denial
//! reason); animation ids are BND entry filenames. See the generator's header.
//!
//! `W_Event3110` plays clip `a000_003000`, not 3110 (all eleven bosses checked), so a row carries
//! [`Move::fire`] (written to the request field) and [`Move::played`] (on screen); the format
//! spells the second only when it differs.
//!
//! A grab is an ordinary attack whose `AtkParam_Npc` row has `throwTypeId != 0`, not a 4000-band
//! animation or TimeAct event 304: the 4000-band clips are reached by the bare names
//! `W_ThrowAtk`/`W_ThrowDef`, which is why none has a transition on any of the 409 creatures
//! swept. See [`Throw`] and [`Denial::ThrowResultClip`].

// Pure parsing, ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

use crate::settings::Bucket;

/// The generated table, compiled in.
///
/// Regenerate with `scripts/er-moveset-table-gen.py --out crates/er-npc-possess/data/moveset.tbl`;
/// `moveset_table_regenerates_identically` in `tests` re-runs the generator and diffs when the
/// corpus is present.
pub(crate) const TABLE_TEXT: &str = include_str!("../../data/moveset.tbl");

/// Grammar version. The generator writes it and the parser refuses anything else, so a format
/// change cannot silently be read with the old column meanings.
pub(crate) const TABLE_VERSION: u32 = 4;

/// Which spelling of an animation ID this creature actually answers to.
///
/// `W_Event` is an alias layer, not a total one (88.4% num==anim-id across the corpus against 100%
/// for `W_Step` in 6000-6023): c2120's dodges (6000/6001/6002/6003/6011) are reachable under
/// `W_Step`, `W_RideStep`, `W_Ridden_Enemy_Step` and `W_Ride_Enemy_Step` and no `W_Event` name.
///
/// [`Self::Event`] is the field write at `CSChrEventModule+0x18`; the rest need
/// `PlayAnimationByBehaviorName`, so the generator prefers `Event`. Resolved per creature from its
/// own event table, never from the id band: c4500 declares `W_Step6000`..`W_Step6023` and fires
/// none; c2120 declares the same range and fires five.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Prefix {
    /// The field write. No game address, and the default for everything that has one.
    Event,
    Attack,
    Step,
    GuardAttack,
    GoalAction,
    RideAttack,
    RideStep,
    RiddenEnemyAttack,
    RideEnemyAttack,
    RiddenEnemyStep,
    RideEnemyStep,
}

impl Prefix {
    const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Event),
            1 => Some(Self::Attack),
            2 => Some(Self::Step),
            3 => Some(Self::GuardAttack),
            4 => Some(Self::GoalAction),
            5 => Some(Self::RideAttack),
            6 => Some(Self::RideStep),
            7 => Some(Self::RiddenEnemyAttack),
            8 => Some(Self::RideEnemyAttack),
            9 => Some(Self::RiddenEnemyStep),
            10 => Some(Self::RideEnemyStep),
            _ => None,
        }
    }

    /// The literal the behaviour graph spells. Concatenated with the id at `%04d` to make the
    /// event name -- `W_Step6000`, `W_GoalAction3501`.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Event => "W_Event",
            Self::Attack => "W_Attack",
            Self::Step => "W_Step",
            Self::GuardAttack => "W_GuardAttack",
            Self::GoalAction => "W_GoalAction",
            Self::RideAttack => "W_Ride_Attack_",
            Self::RideStep => "W_RideStep",
            Self::RiddenEnemyAttack => "W_Ridden_Enemy_Attack",
            Self::RideEnemyAttack => "W_Ride_Enemy_Attack",
            Self::RiddenEnemyStep => "W_Ridden_Enemy_Step",
            Self::RideEnemyStep => "W_Ride_Enemy_Step",
        }
    }

    /// Can this be fired without resolving a game function address?
    pub(crate) const fn is_field_write(self) -> bool {
        matches!(self, Self::Event)
    }
}

/// One way this attack can turn into a grab.
///
/// `CS::ChrDamageModule::ApplyDamage` reads
/// `AtkParam.throwTypeId` off the hit that just landed and, before it calculates any damage,
/// calls `CSChrThrowModule::InitThrow(attackerThrowModule, victimChrIns, throwTypeId)`.
/// `CSThrowNode::ValidateAttemptAndReturnParamId` then walks `ThrowParam` looking for a row whose
/// `AtkChrId` is the attacker's `ChrIns::npcId`, whose `DefChrId` is the victim's, and whose
/// `throwTypeId` matches. On a match the throw system drives both parties into that row's
/// `atkAnimId`/`defAnimId` -- the 4000-band clips, reached through the bare behaviour names
/// `W_ThrowAtk`/`W_ThrowDef` and never by id. This is the row's half: the victim and the range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Throw {
    /// `ThrowParam.DefChrId` -- the victim's `ChrIns::npcId`, matched exactly, not as a wildcard.
    /// `0` is the player, and it is `0` for 189 of the 190 creature rows in the shipped
    /// regulation; the single exception is c4280 grabbing c3300.
    pub(crate) victim_chr: u32,
    /// `ThrowParam.Dist` in decimetres (the table is integers-only). Shipped range 50 to 1000, most
    /// rows 100.
    pub(crate) range_dm: u16,
}

impl Throw {
    /// `ThrowParam.Dist` back in the metres the dispatcher measures distance in.
    pub(crate) fn range_m(self) -> f32 {
        f32::from(self.range_dm) / 10.0
    }

    /// Is the required victim the player's own body (co-located with the creature, so always in
    /// reach)?
    pub(crate) const fn victim_is_player(self) -> bool {
        self.victim_chr == 0
    }
}

/// Every `ThrowParam` row one attack can complete, inline and `Copy`.
///
/// Fixed-size because [`Move`] is `Copy`. Four slots against a measured maximum of two (over all
/// 409 creatures only c4280's a3006 matches two rows).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Throws {
    slots: [Option<Throw>; Self::CAPACITY],
}

impl Throws {
    pub(crate) const CAPACITY: usize = 4;

    /// No throw: an ordinary attack.
    pub(crate) const NONE: Self = Self {
        slots: [None; Self::CAPACITY],
    };

    /// Append, dropping past [`Self::CAPACITY`]: an overflow costs one alternative victim, and the
    /// move stays marked a grab.
    fn push(&mut self, throw: Throw) {
        if let Some(slot) = self.slots.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(throw);
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = Throw> + '_ {
        self.slots.iter().filter_map(|slot| *slot)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.slots.iter().all(Option::is_none)
    }

    /// Can this grab reach a victim, given the live distance to the nearest hostile?
    ///
    /// `None` means nothing is loaded nearby. A player-victim throw is always reachable; another
    /// victim must be within `ThrowParam.Dist` of the nearest hostile. Necessary, not sufficient:
    /// the victim's `ChrIns::npcId` and `ThrowPoseChecks`' angle and vertical gates are left to the
    /// game.
    pub(crate) fn reachable(&self, distance_m: Option<f32>) -> bool {
        self.iter().any(|throw| {
            throw.victim_is_player()
                || distance_m.is_some_and(|distance| distance <= throw.range_m())
        })
    }
}

/// How far an attack reaches, in bands rather than metres.
///
/// From the `AtkParam_Npc` hit-capsule radius for melee and `Bullet.dist` for projectiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reach {
    /// A real behaviour row with no damaging hit capsule to measure.
    Unknown,
    Close,
    Mid,
    Far,
}

impl Reach {
    const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Unknown),
            1 => Some(Self::Close),
            2 => Some(Self::Mid),
            3 => Some(Self::Far),
            _ => None,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Close => "close",
            Self::Mid => "mid",
            Self::Far => "far",
        }
    }
}

const fn bucket_from_code(code: u8) -> Option<Bucket> {
    match code {
        0 => Some(Bucket::Light),
        1 => Some(Bucket::Heavy),
        2 => Some(Bucket::Ranged),
        3 => Some(Bucket::Movement),
        _ => None,
    }
}

/// Why an animation the generator looked at is not offered.
///
/// [`crate::moveset::derived`] writes every denial, with its reason, into
/// `er-npc-possess.derived.toml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Denial {
    /// The event name exists in the graph's string table, but no transition consumes it. Firing it
    /// would resolve and then do nothing.
    NotFireable,
    /// A transition consumes it and lands on a real state, but that state plays no clip.
    NoClip,
    /// Fireable, with a clip, but the TimeAct carries no ability event -- so it is an animation
    /// with no damage window: a flourish, a turn, or an unused take.
    NoDamageWindow,
    /// Its behaviour row says `AtkParam_Npc`, and the row it names is not in the param. Malenia's
    /// 3025 is the worked example: judge 350 resolves to `2120350`, which does not exist.
    MissingAtkRow,
    /// The only thing its ability events do is apply a SpEffect. Not an attack.
    SpEffectOnly,
    /// The TimeAct names a behaviour id that `BehaviorParam` does not have a row for.
    UnresolvedBehavior,
    /// The clip the throw system plays once a grab is accepted: `CSChrThrowModule::PlayThrowAnim`
    /// reaches it through the bare names `W_ThrowAtk`/`W_ThrowDef`, the `ThrowParam` row choosing
    /// the clip. 108 animations carry TimeAct event 304 `ThrowAttackBehavior`, all in the 4000 band,
    /// none fireable under any prefix. The grab itself is a 3000-band attack; see [`Throw`].
    ThrowResultClip,
    // Reason code 7 is retired, not recycled, so an older table cannot be misread.
    /// Not a generator verdict: the runtime watchdog saw this animation softlock the creature and
    /// wrote it back. See [`crate::moveset::watchdog`].
    UnusableAtRuntime,
}

impl Denial {
    const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::NotFireable),
            2 => Some(Self::NoClip),
            3 => Some(Self::NoDamageWindow),
            4 => Some(Self::MissingAtkRow),
            5 => Some(Self::SpEffectOnly),
            6 => Some(Self::UnresolvedBehavior),
            9 => Some(Self::UnusableAtRuntime),
            10 => Some(Self::ThrowResultClip),
            _ => None,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::NotFireable => "not-fireable",
            Self::NoClip => "no-clip",
            Self::NoDamageWindow => "no-damage-window",
            Self::MissingAtkRow => "missing-atk-row",
            Self::SpEffectOnly => "speffect-only",
            Self::UnresolvedBehavior => "unresolved-behavior",
            Self::UnusableAtRuntime => "unusable-at-runtime",
            Self::ThrowResultClip => "throw-result-clip",
        }
    }
}

/// One thing a possessed creature can be told to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Move {
    /// The id written into `CSChrEventModule::requestAnimationId`, the one that must be fireable.
    pub(crate) fire: i32,
    /// The animation that actually appears. Equal to [`Self::fire`] except for `W_Event3110`.
    pub(crate) played: i32,
    pub(crate) bucket: Bucket,
    /// Position within the bucket, ascending by the generator's `duration x damage` score; stable
    /// across regenerations.
    pub(crate) rank: u8,
    pub(crate) reach: Reach,
    /// The `ThrowParam` rows this attack can complete, empty for an ordinary one.
    ///
    /// Non-empty means a grab initiator: its `AtkParam_Npc` row has a non-zero `throwTypeId` and a
    /// `ThrowParam` row pairs this creature with a victim. See [`Throw`]. 153 of the 9426 shipped
    /// moves across 78 creatures, all in the 3000 band (169 `(animation, throwTypeId)` pairs).
    pub(crate) throws: Throws,
    /// Which event-name spelling reaches this animation on this creature; see [`Prefix`].
    pub(crate) prefix: Prefix,
    /// When the last damage window closes, in centiseconds from the clip start; after it a press
    /// is a combo, not an interruption. Compared against
    /// `CSChrTimeActModule::animQueue[readIdx].localTime` by [`crate::moveset::chain`]. `None`
    /// (no resolvable ability event, almost always a step or dodge) is committed for the whole
    /// clip.
    pub(crate) chain_from_cs: Option<u16>,
}

impl Move {
    /// Is this a grab -- an attack that starts a throw when it lands?
    pub(crate) fn grab(&self) -> bool {
        !self.throws.is_empty()
    }

    /// [`Self::chain_from_cs`] in the seconds the game's own animation clock counts in.
    pub(crate) fn chain_from_s(&self) -> Option<f32> {
        self.chain_from_cs.map(|cs| f32::from(cs) / 100.0)
    }
}

/// Everything the table knows about one creature.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Moveset {
    pub(crate) moves: Vec<Move>,
    /// Animations considered and withheld, with the reason. Sorted by animation id.
    pub(crate) denials: Vec<(i32, Denial)>,
}

impl Moveset {
    pub(crate) fn is_empty(&self) -> bool {
        self.moves.is_empty()
    }

    /// The moves in one bucket, in rank order.
    pub(crate) fn bucket(&self, bucket: Bucket) -> impl Iterator<Item = &Move> {
        self.moves.iter().filter(move |m| m.bucket == bucket)
    }

    pub(crate) fn find(&self, fire: i32) -> Option<&Move> {
        self.moves.iter().find(|m| m.fire == fire)
    }

    /// The move behind an animation the creature is observed to be playing.
    ///
    /// [`Move::played`] first, then [`Move::fire`]: `CSChrTimeActModule` reports what is on
    /// screen, 3000 for `W_Event3110`.
    pub(crate) fn playing(&self, animation: i32) -> Option<&Move> {
        // `animQueue[].animId` is raw, `<group> * 1000000 + <id>`, and the generator collapses
        // with `% 1000000` (measured 2026-09-02: c3700 reports 3009000 and 3009500).
        let collapsed = animation.rem_euclid(1_000_000);
        self.moves
            .iter()
            .find(|m| m.played == animation || m.played == collapsed)
            .or_else(|| {
                self.moves
                    .iter()
                    .find(|m| m.fire == animation || m.fire == collapsed)
            })
    }

    /// Move an animation out of the offered set and record why.
    ///
    /// Used by the `[chr.*] unusable` override and by the watchdog. Idempotent: denying something
    /// already denied does not duplicate the entry.
    pub(crate) fn deny(&mut self, fire: i32, reason: Denial) -> bool {
        let removed = self.moves.iter().position(|m| m.fire == fire);
        if let Some(index) = removed {
            self.moves.remove(index);
        }
        if self.denials.iter().any(|(id, _)| *id == fire) {
            return removed.is_some();
        }
        let at = self.denials.partition_point(|(id, _)| *id < fire);
        self.denials.insert(at, (fire, reason));
        removed.is_some()
    }

    /// Re-admit a denied animation, for the `[chr.*] usable` override.
    ///
    /// It comes back in [`Bucket::Light`] at the end of the rank order with [`Reach::Unknown`]: the
    /// numbers that would classify it live in `regulation.bin`.
    pub(crate) fn admit(&mut self, fire: i32) -> bool {
        if self.moves.iter().any(|m| m.fire == fire) {
            return false;
        }
        self.denials.retain(|(id, _)| *id != fire);
        let rank = self
            .moves
            .iter()
            .filter(|m| m.bucket == Bucket::Light)
            .map(|m| u16::from(m.rank) + 1)
            .max()
            .unwrap_or(0);
        self.moves.push(Move {
            fire,
            played: fire,
            bucket: Bucket::Light,
            rank: u8::try_from(rank).unwrap_or(u8::MAX),
            reach: Reach::Unknown,
            // The `ThrowParam` join cannot be redone in process; the game still throws if it is.
            throws: Throws::NONE,
            prefix: Prefix::Event,
            // Unmeasured: committed for the whole clip.
            chain_from_cs: None,
        });
        true
    }
}

/// The version the compiled-in table declares, read at compile time so a mismatch fails the build.
const fn declared_version(text: &str) -> u32 {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'#' {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            index += 1;
            continue;
        }
        if bytes[index] == b'\n' || bytes[index] == b'\r' {
            index += 1;
            continue;
        }
        if bytes[index] != b'v' {
            return 0;
        }
        let mut version = 0;
        let mut digit = index + 1;
        while digit < bytes.len() && bytes[digit] >= b'0' && bytes[digit] <= b'9' {
            version = version * 10 + (bytes[digit] - b'0') as u32;
            digit += 1;
        }
        return version;
    }
    0
}

const _: () = assert!(
    declared_version(TABLE_TEXT) == TABLE_VERSION,
    "data/moveset.tbl declares a grammar version this parser was not written for -- regenerate \
     with scripts/er-moveset-table-gen.py and update moveset::table"
);

/// Parse the grab suffix: `g<victim>,<rangeDm>[+<victim>,<rangeDm>]...`.
///
/// `None` when malformed, so the whole entry is skipped rather than a grab downgraded to an
/// attack that `allow_grabs = false` would no longer withhold.
fn parse_throws(spec: &str) -> Option<Throws> {
    let mut throws = Throws::NONE;
    for row in spec.split('+') {
        let (victim, range) = row.split_once(',')?;
        throws.push(Throw {
            victim_chr: victim.parse().ok()?,
            range_dm: range.parse().ok()?,
        });
    }
    (!throws.is_empty()).then_some(throws)
}

/// Parse `<fired>[=<played>][w<chainFromCs>][g<victim>,<rangeDm>[+...]]:<bucket>:<rank>:<reach>[:<prefix>]`.
fn parse_move(field: &str) -> Option<Move> {
    let mut parts = field.split(':');
    let head = parts.next()?;
    let bucket = bucket_from_code(parts.next()?.parse().ok()?)?;
    let rank = parts.next()?.parse().ok()?;
    let reach = Reach::from_code(parts.next()?.parse().ok()?)?;
    // The prefix column is omitted for `W_Event`.
    let prefix = match parts.next() {
        Some(code) => Prefix::from_code(code.parse().ok()?)?,
        None => Prefix::Event,
    };
    if parts.next().is_some() {
        return None;
    }
    // The grab suffix is `g` and everything after it (the spec holds no `g`).
    let (head, throws) = match head.split_once('g') {
        Some((rest, spec)) => (rest, parse_throws(spec)?),
        None => (head, Throws::NONE),
    };
    // Then the chain window, `w` and digits: `3006w45g0,100` is (3006, 0.45 s, grab). Absent means
    // unmeasured, not zero.
    let (head, chain_from_cs) = match head.split_once('w') {
        Some((rest, window)) => (rest, Some(window.parse().ok()?)),
        None => (head, None),
    };
    let (fire, played) = match head.split_once('=') {
        Some((fire, played)) => (fire.parse().ok()?, played.parse().ok()?),
        None => {
            let fire = head.parse().ok()?;
            (fire, fire)
        }
    };
    Some(Move {
        fire,
        played,
        bucket,
        rank,
        reach,
        throws,
        prefix,
        chain_from_cs,
    })
}

/// Parse `!<fired>:<reason>`.
fn parse_denial(field: &str) -> Option<(i32, Denial)> {
    let (fire, reason) = field.strip_prefix('!')?.split_once(':')?;
    Some((fire.parse().ok()?, Denial::from_code(reason.parse().ok()?)?))
}

/// Parse one creature's line. `None` for a comment, the version marker, or a blank.
///
/// A field that does not parse is skipped rather than failing the line.
pub(crate) fn parse_line(line: &str) -> Option<(u32, Moveset)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') || line.starts_with('v') {
        return None;
    }
    let (chr, rest) = line.split_once(' ')?;
    let chr = chr.parse().ok()?;
    let mut moveset = Moveset::default();
    for field in rest.split_whitespace() {
        if field.starts_with('!') {
            if let Some(denial) = parse_denial(field) {
                moveset.denials.push(denial);
            }
        } else if let Some(entry) = parse_move(field) {
            moveset.moves.push(entry);
        }
    }
    Some((chr, moveset))
}

/// The moveset for one creature, by numeric chr id (`c4500` is `4500`).
///
/// Scans the compiled-in text; called once per possession.
pub(crate) fn lookup(chr_id: u32) -> Option<Moveset> {
    let wanted = chr_id.to_string();
    for line in TABLE_TEXT.lines() {
        let Some(rest) = line.strip_prefix(&wanted) else {
            continue;
        };
        if !rest.starts_with(' ') {
            continue;
        }
        return parse_line(line).map(|(_, moveset)| moveset);
    }
    None
}

/// Every creature the table covers, for the status line and for tests.
pub(crate) fn chr_ids() -> impl Iterator<Item = u32> {
    TABLE_TEXT
        .lines()
        .filter_map(|line| parse_line(line).map(|(chr, _)| chr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_compiled_in_table_declares_the_version_this_parser_reads() {
        assert_eq!(declared_version(TABLE_TEXT), TABLE_VERSION);
    }

    #[test]
    fn every_line_of_the_shipped_table_parses() {
        let mut chrs = 0;
        let mut moves = 0;
        let mut denials = 0;
        for line in TABLE_TEXT.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('v') {
                continue;
            }
            let (chr, moveset) =
                parse_line(line).unwrap_or_else(|| panic!("unparsable line: {line}"));
            assert!(chr > 0, "chr id 0 in: {line}");
            // Fields skip silently, so the totals are asserted.
            chrs += 1;
            moves += moveset.moves.len();
            denials += moveset.denials.len();
        }
        assert!(chrs > 200, "only {chrs} creatures in the table");
        assert!(moves > 2000, "only {moves} moves in the table");
        assert!(
            denials > 0,
            "no denials at all -- the reasons are not being shipped"
        );
    }

    /// The systematic exception, asserted against the shipped data rather than trusted.
    #[test]
    fn w_event_3110_is_recorded_as_playing_3000() {
        let mut seen = 0;
        for chr in chr_ids() {
            let Some(moveset) = lookup(chr) else { continue };
            let Some(entry) = moveset.find(3110) else {
                continue;
            };
            assert_eq!(
                entry.played, 3000,
                "c{chr} W_Event3110 should play a000_003000, not {}",
                entry.played
            );
            assert_ne!(entry.fire, entry.played);
            seen += 1;
        }
        assert!(seen >= 10, "only {seen} creatures carry the 3110 exception");
    }

    /// Nothing in the offered set may also be denied, or the derived file would tell the player
    /// an animation is both available and withheld.
    #[test]
    fn no_animation_is_both_offered_and_denied() {
        for chr in chr_ids() {
            let moveset = lookup(chr).expect("listed chr must look up");
            for entry in &moveset.moves {
                assert!(
                    !moveset.denials.iter().any(|(id, _)| *id == entry.fire),
                    "c{chr} {} is both offered and denied",
                    entry.fire
                );
            }
        }
    }

    /// Ranks inside a bucket are a dense 0..n; the dispatcher cycles by index.
    #[test]
    fn ranks_are_dense_within_every_bucket() {
        for chr in chr_ids() {
            let moveset = lookup(chr).expect("listed chr must look up");
            for bucket in [
                Bucket::Light,
                Bucket::Heavy,
                Bucket::Ranged,
                Bucket::Movement,
            ] {
                let mut ranks: Vec<u8> = moveset.bucket(bucket).map(|m| m.rank).collect();
                ranks.sort_unstable();
                for (index, rank) in ranks.iter().enumerate() {
                    assert_eq!(
                        usize::from(*rank),
                        index,
                        "c{chr} {:?} ranks are not dense: {ranks:?}",
                        bucket
                    );
                }
            }
        }
    }

    #[test]
    fn a_move_field_round_trips() {
        let parsed = parse_move("3110=3000g0,100:2:4:3").expect("well-formed");
        assert_eq!(parsed.fire, 3110);
        assert_eq!(parsed.played, 3000);
        assert_eq!(parsed.bucket, Bucket::Ranged);
        assert_eq!(parsed.rank, 4);
        assert_eq!(parsed.reach, Reach::Far);
        assert_eq!(parsed.prefix, Prefix::Event);
        assert!(parsed.grab());
        assert_eq!(
            parsed.throws.iter().collect::<Vec<_>>(),
            vec![Throw {
                victim_chr: 0,
                range_dm: 100
            }]
        );
        let plain = parse_move("3001:0:0:1").expect("well-formed");
        assert_eq!(plain.fire, plain.played);
        assert!(!plain.grab());
        assert_eq!(plain.reach, Reach::Close);
        assert_eq!(plain.chain_from_cs, None);
    }

    /// The window sits between the played id and the grab spec.
    #[test]
    fn a_chain_window_parses_beside_a_played_id_and_a_grab_spec() {
        let full = parse_move("3110=3000w947g0,100:2:4:3").expect("well-formed");
        assert_eq!(full.fire, 3110);
        assert_eq!(full.played, 3000);
        assert_eq!(full.chain_from_cs, Some(947));
        assert!(full.grab());
        let bare = parse_move("3000w947:0:0:1").expect("well-formed");
        assert_eq!(bare.chain_from_cs, Some(947));
        assert_eq!(bare.fire, 3000);
    }

    /// Centiseconds in, seconds out.
    #[test]
    fn the_window_converts_from_centiseconds_to_the_seconds_the_game_counts_in() {
        let entry = parse_move("3000w947:0:0:1").expect("well-formed");
        assert_eq!(entry.chain_from_s(), Some(9.47));
        assert_eq!(parse_move("3000:0:0:1").unwrap().chain_from_s(), None);
    }

    /// A window that will not parse costs the whole entry.
    #[test]
    fn a_malformed_window_rejects_the_entry_rather_than_dropping_the_window() {
        assert!(parse_move("3000wxyz:0:0:1").is_none());
        assert!(parse_move("3000w:0:0:1").is_none());
    }

    /// `Moveset::playing` finds `W_Event3110` by what is on screen.
    #[test]
    fn the_played_animation_finds_the_move_even_when_it_is_not_the_fired_id() {
        let (_, moveset) = parse_line("4500 3110=3000w947:2:0:3 3001w853:2:1:3").expect("parses");
        assert_eq!(moveset.playing(3000).map(|m| m.fire), Some(3110));
        assert_eq!(moveset.playing(3001).map(|m| m.fire), Some(3001));
        assert!(moveset.playing(9999).is_none());
    }

    /// c4280's a3006 matches two `ThrowParam` rows, one a creature victim.
    #[test]
    fn a_grab_can_name_more_than_one_victim() {
        let parsed = parse_move("3006g0,100+3300,100:0:0:1").expect("well-formed");
        assert_eq!(
            parsed.throws.iter().collect::<Vec<_>>(),
            vec![
                Throw {
                    victim_chr: 0,
                    range_dm: 100
                },
                Throw {
                    victim_chr: 3300,
                    range_dm: 100
                },
            ]
        );
        assert!(
            parsed
                .throws
                .iter()
                .next()
                .expect("first")
                .victim_is_player()
        );
        assert!(
            !parsed
                .throws
                .iter()
                .nth(1)
                .expect("second")
                .victim_is_player()
        );
    }

    /// A mangled grab spec costs the whole entry.
    #[test]
    fn a_malformed_grab_spec_rejects_the_entry_rather_than_dropping_the_grab() {
        assert!(parse_move("3006g:0:0:1").is_none());
        assert!(parse_move("3006gnonsense:0:0:1").is_none());
        assert!(parse_move("3006g0:0:0:1").is_none());
        assert!(parse_move("3006g0,:0:0:1").is_none());
    }

    /// The reach gate, which is what makes `allow_grabs` refuse for a stated reason.
    #[test]
    fn a_player_victim_throw_is_always_reachable_and_a_creature_one_is_not() {
        let player = parse_move("3016g0,100:0:0:1").expect("well-formed").throws;
        assert!(player.reachable(None));
        assert!(player.reachable(Some(200.0)));

        let creature = parse_move("3006g3300,100:0:0:1")
            .expect("well-formed")
            .throws;
        assert!(creature.reachable(Some(9.9)), "9.9 m is inside a 10 m Dist");
        assert!(!creature.reachable(Some(10.1)));
        assert!(!creature.reachable(None), "nothing loaded is not a victim");
        // Inclusive here, exclusive in the game (`ThrowPoseChecks`: `if (distance <
        // GetDist(row))`), which measures between physics positions or the
        // `judgeRangeBasePosDmyId1/2` dummy polys (`GetPlayerThrowPositions`). Generous on purpose.
        assert!(creature.reachable(Some(10.0)));

        // The two-victim case falls back to the player half, which always holds.
        let both = parse_move("3006g0,100+3300,100:0:0:1")
            .expect("well-formed")
            .throws;
        assert!(both.reachable(None));

        assert!(
            !Throws::NONE.reachable(None),
            "an empty set reaches nothing"
        );
        assert!(!Throws::NONE.reachable(Some(0.0)));
    }

    /// Past capacity the move stays a grab and loses only an alternative victim.
    #[test]
    fn more_victims_than_there_are_slots_costs_a_victim_and_not_the_grab() {
        let spec: String = (0..Throws::CAPACITY + 3)
            .map(|index| format!("{}{index},50", if index == 0 { "" } else { "+" }))
            .collect();
        let parsed = parse_move(&format!("3006g{spec}:0:0:1")).expect("well-formed");
        assert!(parsed.grab());
        assert_eq!(parsed.throws.iter().count(), Throws::CAPACITY);
    }

    #[test]
    fn a_malformed_field_is_skipped_and_the_rest_of_the_line_survives() {
        let (chr, moveset) =
            parse_line("4500 3000:0:0:1 nonsense 3001:1:0:2 !3013:3 !bad").expect("parses");
        assert_eq!(chr, 4500);
        assert_eq!(moveset.moves.len(), 2);
        assert_eq!(moveset.denials, vec![(3013, Denial::NoDamageWindow)]);
    }

    #[test]
    fn comments_and_the_version_marker_are_not_creatures() {
        assert!(parse_line("# a comment").is_none());
        assert!(parse_line("v1").is_none());
        assert!(parse_line("").is_none());
    }

    #[test]
    fn denying_moves_an_entry_across_and_admitting_brings_it_back() {
        let (_, mut moveset) = parse_line("4500 3000:0:0:1 3001:0:1:1").expect("parses");
        assert!(moveset.deny(3001, Denial::UnusableAtRuntime));
        assert!(moveset.find(3001).is_none());
        assert_eq!(moveset.denials, vec![(3001, Denial::UnusableAtRuntime)]);
        // Idempotent.
        assert!(!moveset.deny(3001, Denial::UnusableAtRuntime));
        assert_eq!(moveset.denials.len(), 1);
        assert!(moveset.admit(3001));
        assert!(moveset.find(3001).is_some());
        assert!(moveset.denials.is_empty());
    }

    #[test]
    fn a_known_boss_looks_up_with_a_usable_moveset() {
        // c4500, the Flying Dragon, the reference creature for the offline findings.
        let dragon = lookup(4500).expect("c4500 must be in the table");
        assert!(dragon.moves.len() >= 15, "{}", dragon.moves.len());
        assert!(dragon.bucket(Bucket::Ranged).count() >= 1);
        assert!(dragon.bucket(Bucket::Light).count() >= 1);
        assert!(dragon.bucket(Bucket::Heavy).count() >= 1);
        // Its two declared-but-stateless attack events, from the corpus sweep.
        for id in [3014, 3019] {
            assert_eq!(
                dragon
                    .denials
                    .iter()
                    .find(|(a, _)| *a == id)
                    .map(|(_, r)| *r),
                Some(Denial::NotFireable),
                "c4500 {id} should be declared-but-not-fireable"
            );
        }
    }

    /// The shipped table carries grabs, all fireable 3000-band attacks (zero means the
    /// `ThrowParam` join broke).
    #[test]
    fn the_shipped_table_carries_real_grabs_and_every_one_is_a_fireable_attack() {
        let mut grabs = 0;
        let mut creatures = 0;
        for chr in chr_ids() {
            let Some(moveset) = lookup(chr) else { continue };
            let here = moveset.moves.iter().filter(|entry| entry.grab()).count();
            if here > 0 {
                creatures += 1;
            }
            grabs += here;
            for entry in moveset.moves.iter().filter(|entry| entry.grab()) {
                assert!(
                    (3000..4000).contains(&entry.fire),
                    "c{chr} {} is marked a grab but is not in the attack band",
                    entry.fire
                );
                assert!(
                    entry.throws.iter().count() <= Throws::CAPACITY,
                    "c{chr} {} overflowed its victim list",
                    entry.fire
                );
                for throw in entry.throws.iter() {
                    assert!(
                        throw.range_dm > 0,
                        "c{chr} {} has a zero-range ThrowParam row",
                        entry.fire
                    );
                }
            }
        }
        assert!(
            grabs >= 150 && creatures >= 70,
            "only {grabs} grabs across {creatures} creatures -- the ThrowParam join is not \
             producing what the corpus sweep measured (153 across 78)"
        );
    }

    /// The 4000-band clips are denied with their own reason, not `not-fireable`.
    #[test]
    fn the_throw_result_clips_are_denied_with_their_own_reason() {
        let mut clips = 0;
        for chr in chr_ids() {
            let Some(moveset) = lookup(chr) else { continue };
            for (animation, reason) in &moveset.denials {
                if *reason != Denial::ThrowResultClip {
                    continue;
                }
                assert!(
                    (4000..5000).contains(animation),
                    "c{chr} {animation} is a throw-result clip outside the 4000 band"
                );
                clips += 1;
            }
        }
        assert!(
            clips >= 50,
            "only {clips} throw-result clips reported -- 88 fall inside a creature's span"
        );
    }

    /// Malenia, whose grab the config file names: both halves of the mechanism on her line.
    #[test]
    fn malenias_grab_is_an_attack_and_her_4100_is_a_throw_result_clip() {
        let malenia = lookup(2120).expect("c2120 must be in the table");
        let grab = malenia
            .moves
            .iter()
            .find(|entry| entry.grab())
            .expect("c2120 has a grab initiator");
        assert!((3000..4000).contains(&grab.fire), "{}", grab.fire);
        assert!(
            grab.throws.iter().all(|throw| throw.victim_is_player()),
            "c2120 grabs the player"
        );
        for clip in [4100, 4101] {
            assert_eq!(
                malenia
                    .denials
                    .iter()
                    .find(|(a, _)| *a == clip)
                    .map(|(_, r)| *r),
                Some(Denial::ThrowResultClip),
                "c2120 a{clip} should be reported as the throw system's clip"
            );
        }
    }

    /// Dodges have no `W_Event` name, so every step ships with the by-name prefix.
    #[test]
    fn every_step_ships_with_a_by_name_prefix_and_never_the_field_write() {
        let mut steps = 0;
        for chr in chr_ids() {
            let Some(moveset) = lookup(chr) else { continue };
            for entry in moveset.bucket(Bucket::Movement) {
                assert!(
                    !entry.prefix.is_field_write(),
                    "c{chr} {} is a step claiming the W_Event field write, which cannot reach it",
                    entry.fire
                );
                assert_eq!(entry.prefix, Prefix::Step);
                steps += 1;
            }
        }
        assert!(
            steps > 1000,
            "only {steps} dodges in the whole table -- the by-name fallback is not doing its job"
        );
    }

    /// ...and most moves still use the field write.
    #[test]
    fn most_moves_still_cost_no_game_address() {
        let (mut field_write, mut by_name) = (0, 0);
        for chr in chr_ids() {
            let Some(moveset) = lookup(chr) else { continue };
            for entry in &moveset.moves {
                if entry.prefix.is_field_write() {
                    field_write += 1;
                } else {
                    by_name += 1;
                }
            }
        }
        assert!(
            field_write > by_name,
            "{by_name} moves need PlayAnimationByBehaviorName against {field_write} that do not"
        );
    }

    #[test]
    fn only_the_event_prefix_is_a_field_write() {
        assert!(Prefix::Event.is_field_write());
        for other in [
            Prefix::Attack,
            Prefix::Step,
            Prefix::GuardAttack,
            Prefix::GoalAction,
            Prefix::RideAttack,
            Prefix::RideStep,
            Prefix::RiddenEnemyAttack,
            Prefix::RideEnemyAttack,
            Prefix::RiddenEnemyStep,
            Prefix::RideEnemyStep,
        ] {
            assert!(!other.is_field_write(), "{other:?}");
            assert!(other.name().starts_with("W_"));
        }
    }

    /// The omitted prefix column means `W_Event`.
    #[test]
    fn an_absent_prefix_column_reads_as_the_field_write() {
        assert_eq!(parse_move("3000:0:0:1").unwrap().prefix, Prefix::Event);
        assert_eq!(parse_move("6000:3:0:0:2").unwrap().prefix, Prefix::Step);
        assert!(
            parse_move("6000:3:0:0:99").is_none(),
            "an unknown prefix code must be refused"
        );
    }

    /// Few creatures classify zero attacks. A third of the roster does not own its TimeAct (c4351
    /// Godrick Knight's `.anibnd` is a skeleton; the 435x family plays out of `c4350.tae`), and
    /// joining by chr id on both sides made 133 creatures attackless; see
    /// `scripts/er-moveset-tae-owner.py`. 25 creatures have no attack animations (Balloon Dummy,
    /// Talk Dummy, Ranni, the Two Fingers, an owl) and 20 more nothing fireable.
    #[test]
    fn only_a_handful_of_creatures_in_the_shipped_table_have_no_attacks_at_all() {
        let mut attackless = Vec::new();
        let mut attacks = 0;
        for chr in chr_ids() {
            let Some(moveset) = lookup(chr) else { continue };
            let mine = moveset
                .moves
                .iter()
                .filter(|entry| entry.bucket != Bucket::Movement)
                .count();
            attacks += mine;
            if mine == 0 {
                attackless.push(chr);
            }
        }
        assert!(
            attackless.len() <= 45,
            "{} creatures in the shipped table classify zero attacks: {attackless:?}. Above about \
             forty-five this is the TimeAct join failing, not the roster -- run \
             `scripts/er-moveset-coverage.py --check`, which names the cause per creature.",
            attackless.len()
        );
        assert!(
            attacks > 7000,
            "only {attacks} attacks in the whole table; the chr-id TimeAct join used to give 4669 \
             and the family-base join gives 7174"
        );
    }

    /// Measured on the corpus: 4,576 of 4,669 attacks (98.0%) carry a TAE type-0 `ChrActionFlag`
    /// FlagType-86 window, against 510 of 2,252 movement moves. Reading FlagType 4 (the player
    /// combo flag, 0.3% of creature attacks) or the wrong param index would fail this.
    #[test]
    fn nearly_every_attack_in_the_shipped_table_carries_a_real_chain_window() {
        let mut attacks = 0;
        let mut windowed = 0;
        let mut movement = 0;
        for chr in chr_ids() {
            let Some(moveset) = lookup(chr) else { continue };
            for entry in &moveset.moves {
                if entry.bucket == Bucket::Movement {
                    movement += 1;
                    continue;
                }
                attacks += 1;
                windowed += usize::from(entry.chain_from_cs.is_some());
            }
        }
        assert!(attacks > 4000, "only {attacks} attacks in the table");
        assert!(
            movement > 2000,
            "only {movement} movement moves in the table"
        );
        assert!(
            windowed * 100 >= attacks * 95,
            "only {windowed} of {attacks} attacks carry a chain window -- the generator is \
             reading the wrong ChrActionFlag FlagType (86 is the creature one, 4 is the player \
             one) or the wrong param index"
        );
    }

    /// A window past a minute means wrong units; the corpus's longest is 25.53 s.
    #[test]
    fn no_chain_window_is_longer_than_an_animation_could_plausibly_be() {
        for chr in chr_ids() {
            let Some(moveset) = lookup(chr) else { continue };
            for entry in &moveset.moves {
                let Some(from) = entry.chain_from_s() else {
                    continue;
                };
                assert!(
                    (0.0..60.0).contains(&from),
                    "c{chr} {} opens its chain window at {from} s",
                    entry.fire
                );
            }
        }
    }

    #[test]
    fn an_unknown_creature_has_no_moveset_rather_than_an_empty_one() {
        assert!(lookup(999_999).is_none());
    }
}
