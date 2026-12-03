# Elden Ring invasion range: local evidence

## Short answer

The client-side invasion request path does not contain the official server host rune-level range formula. It sends raw player matching fields to the server.

The Python tool therefore does not print a fake official host rune-level bracket. It prints the rune level and weapon matching level the client sends, verifies the request path in the supplied executable, and derives the weapon host range from the installed regulation data.

## Evidence sources

Local evidence used here:

- 1.16.2 Ghidra dump served by the local Ghidra MCP,
- local executable byte-pattern scan,
- installed `regulation.bin`,
- local param layout evidence.

Waygate and the public calculator are useful comparison targets, but neither is treated as authoritative for official server behavior.

## Invasion request path

The inspected request path reaches:

```text
CS::BreakInManager::StartBreakInJob                 0x140a03c70
CS::CSServerInterface::CreateBreakInJob             0x140a16620
CS::CSBreakInTargetListJob::SendRequest             0x140a11390
FromNet::FNBreakInImpl::RequestBreakInTarget        0x141df53e0
FUN_141df5450                                       packet 0x1d builder
```

`FUN_141df5450` copies a `MatchingParametersBuffer` into the outgoing packet. The copied buffer is built by `CS::CSServerInterface::BuildMatchingParametersBuffer` at `0x140a1b9f0`.

`BuildMatchingParametersBuffer` fills the request buffer from live player data:

```text
param_2->characterlevel = pPVar3->level;
param_2->matchmakingWeaponLevel = (ushort)pPVar3->matchmakingWeaponLevel;
```

`RPCMessageWriter::WriteMatchingParametersBuffer` at `0x141e3a230` writes those same raw fields:

```text
WriteU32(... &param_2->characterlevel)
WriteU16(... &param_2->matchmakingWeaponLevel)
```

This proves the client request carries raw rune level and raw weapon matching level. It does not serialize min/max host rune levels.

## Weapon range that can be derived locally

The hostile weapon upper getter at `0x14068caf0` reads a 26-entry upper table from `GameSystemCommonParam`. In the installed regulation bytes, the table is:

```text
[3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15, 17, 18, 19, 20, 21, 22, 24, 25, 25, 25, 25, 25, 25, 25]
```

For an invader matching weapon level `w`:

```text
maxHostMatchingWeaponLevel = upper[w]
minHostMatchingWeaponLevel = first host level h where upper[h] >= w
```

The display mapping for special-upgrade weapons is derived from `ReinforceParamWeapon.maxReinforceLevel` at row offset `0x57`. The common 11-row special-upgrade sequence in the installed regulation is:

```text
special display level:  0  1  2  3   4   5   6   7   8   9  10
matching level sent:    0  2  5  7  10  12  15  17  20  22  25
```

So `RL=15`, regular `WL=3` produces this honest local output:

```text
Rune level sent to server: 15
Weapon matchmaking level sent to server: 3
Official host rune-level range: unavailable from client memory/code
Regular host weapon range: +0 to +6
Somber host weapon range: +0 to +2
```

## Waygate status

Waygate implements a server-side invasion predicate, but it is not official-server proof by itself. Its repository says it is an attempt at implementing the matchmaking protocol, and its level-range fix PR does not include a derivation note or official-server capture.

Use Waygate as a hypothesis and comparison source, not as the source of truth for this tool.

## Tool contract

`scripts/elden_ring_invasion_range.py` is intentionally conservative:

- it verifies known invasion request-path byte-pattern sites in the supplied executable,
- it reads `GameSystemCommonParam` and `ReinforceParamWeapon` from `regulation.bin`,
- it derives weapon host ranges from those bytes,
- it refuses to claim an official host rune-level range from client evidence that does not contain one.
