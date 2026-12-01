# METADATA
# scope: package
# title: Guard Layer Destructive Operations
# authors: ["er-mods-rs"]
# custom:
#   severity: HIGH
#   id: CLAUDE-GUARD-LAYER-DESTRUCTIVE
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]

# Destructive shell operations against the guard layer (`.cupcake`, `.git/hooks`) are denied, so
# a policy change arrives as a reviewable diff rather than a deletion. Reading, grepping, editing
# and testing stay allowed, and Edit/Write are not routed here. This replaces the
# `rulebook_security_guardrails` lockdown, which is off for the reasons in `.cupcake/rulebook.yml`.
#
# Not a defence against a determined agent: `rm -rf .` from the repo root never names `.cupcake`.
package cupcake.policies.claude.guard_layer_destructive_guard

import data.cupcake.system.commands
import rego.v1

# The two paths the rulebook claimed to lock down. Spelled without a trailing
# slash: the operand matcher below supplies its own boundary, and a bare
# `rm -rf .cupcake` names the directory with no slash at all.
guard_layer_paths := {".cupcake", ".git/hooks"}

# Verbs that remove or relocate. Not `chmod`/`chown`: making a new signal executable is ordinary,
# and `chmod -x` cannot be told from it without parsing modes. `git mv` does not match (`git` is
# not a wrapper word), so it is the way to rename a policy.
destructive_verbs := {"rm", "rmdir", "shred", "truncate", "mv"}

halt contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")

	# Every executed text, so `bash -c "rm -rf .cupcake"` is seen and a quoted mention is not.
	some text in commands.input_executed_texts

	# Per SEGMENT, so a destructive verb in one statement cannot borrow a guard
	# path operand from an unrelated one: `rm -f /tmp/x && opa test .cupcake/`
	# must stay allowed.
	some segment in commands.shell_segments(lower(text))

	# The verb from the segment with quoted spans deleted, the path from the raw segment:
	#   * executed_texts leaves `{` inside a quoted span, and `{` is an anchor, so
	#     `python3 -c "s={'rm'}; open('.cupcake/x.rego')"` would put `rm` in command position;
	#   * `rm -rf "$repo/.cupcake"` must still be caught, and deleting quotes would drop it.
	# An executed quoted payload is a text of its own anyway.
	destructive_segment(commands.quotes_removed(segment))

	some path in guard_layer_paths
	segment_names_guard_path(segment, path)

	# A throwaway copy of the guard tree is not the guard layer. See
	# segment_names_only_scratch_copies below for what counts as one.
	not segment_names_only_scratch_copies(segment, path)

	decision := {
		"rule_id": "CLAUDE-GUARD-LAYER-DESTRUCTIVE",
		"reason": concat("", [
			"Destructive shell operation on the guard layer (",
			path,
			") is not permitted. Reading, editing and testing the policy layer are ",
			"allowed -- change it with Edit/Write and record it with git, so the ",
			"change arrives as a reviewable diff rather than a deletion.",
		]),
		"severity": "HIGH",
	}
}

# Command position, so a prose "mv" or a python `rm = 1` in a welded heredoc body is no program.
destructive_segment(segment) if {
	some verb in destructive_verbs
	commands.has_command_verb(segment, verb)
}

# `find ... -delete` / `-exec rm {}` deletes without any verb from the set above.
destructive_segment(segment) if {
	commands.has_command_verb(segment, "find")
	regex.match(`(^|[[:space:]])-(delete|exec|execdir)([[:space:]]|$)`, segment)
}

# `git checkout -- .cupcake`, `git restore .cupcake`, `git clean -fdx .cupcake` discard uncommitted
# guard work. Matched anywhere in the segment, so `git -C <dir> checkout` is covered.
destructive_segment(segment) if {
	commands.has_command_verb(segment, "git")
	regex.match(`(^|[[:space:]])(checkout|restore|clean)([[:space:]]|$)`, segment)
}

# Swapping the directory for a symlink is how a lockdown gets defeated upstream
# (TOB-EQTY-LAB-CUPCAKE-4); it is equally a way to make the real policies stop
# being read.
destructive_segment(segment) if {
	commands.creates_symlink(segment)
}


# The guard path as a path: at a token boundary or after `/`. `notes.cupcake` and
# `scripts/cupcake-hook.sh` do not match.
segment_names_guard_path(segment, path) if {
	escaped := replace(path, ".", `\.`)
	pattern := concat("", [
		`(^|[[:space:]"'=:(/])`,
		escaped,
		`([[:space:]"')/:;,&*]|$)`,
	])
	regex.match(pattern, segment)
}

# Scratch copies of the guard tree are removable: guard changes are developed on a copy, since a
# compile error in the live tree locks every session out. Exempt only when every token naming the
# guard path is a scratch copy, so `mv /tmp/x/.cupcake .cupcake` is caught by its second operand.
#
# A scratch copy, read as a path:
#   * starts at `/tmp/` or `/var/tmp/`, or
#   * has a `target/` before its first guard-path component (`target/...`, `./target/...`,
#     `<abs>/target/...`, `$CLAUDE_PROJECT_DIR/target/...`);
#   * and has no `..`, and no variable, substitution, brace or `~` past one leading
#     `$CLAUDE_PROJECT_DIR`.
#
# Still denied: relative spellings, the repo root, `~` or `$HOME` forms, and any worktree's
# `.cupcake`, which is live for a session in it. Gaps: a symlink into the live tree is invisible
# here; `cd /tmp/... && rm -rf .cupcake` is denied. No new regex: only builtins proven in wasm by
# scripts/check-cupcake-wasm-builtins.py.
segment_names_only_scratch_copies(segment, path) if {
	tokens := [t | some t in guard_path_tokens(segment, path)]
	count(tokens) > 0
	every t in tokens {
		scratch_copy_token(t, path)
	}
}

# Separators that end a path operand. `(`, `)`, `$`, backtick and braces are
# deliberately kept inside the token so scratch_copy_token can refuse them.
token_separators := {
	"\"": " ", "'": " ", "=": " ", ":": " ", ";": " ", ",": " ",
	"&": " ", "|": " ", "<": " ", ">": " ", "\t": " ", "\n": " ", "\r": " ",
}

guard_path_tokens(segment, path) := {t |
	some t in split(strings.replace_n(token_separators, segment), " ")
	token_names_guard_path(t, path)
}

# The token with every component boundary spelled `/` and a `/` at both ends,
# so `/<path>/` can be found with a plain substring test. `(`, `)` and `*` are
# the other boundaries segment_names_guard_path accepts.
slashed_token(token) := concat("", [
	"/",
	strings.replace_n({"(": "/", ")": "/", "*": "/"}, token),
	"/",
])

slashed_path(path) := concat("", ["/", path, "/"])

token_names_guard_path(token, path) if {
	contains(slashed_token(token), slashed_path(path))
}

project_dir_prefixes := ["$claude_project_dir/", "${claude_project_dir}/"]

# The token with the one allowed leading variable resolved to a placeholder
# root, so the rest of the reading can treat it as an absolute path.
resolved_token(token) := concat("", ["/claude-project-dir/", substring(token, count(prefix), -1)]) if {
	some prefix in project_dir_prefixes
	startswith(token, prefix)
} else := token

scratch_unsafe_fragments := ["..", "$", "`", "{", "}", "(", ")", "~", "\\"]

scratch_copy_token(token, path) if {
	resolved := resolved_token(token)
	every fragment in scratch_unsafe_fragments {
		not contains(resolved, fragment)
	}
	scratch_root(resolved, path)
}

scratch_root(resolved, _) if startswith(resolved, "/tmp/")

scratch_root(resolved, _) if startswith(resolved, "/var/tmp/")

# `target/` must come before the first guard-path component, so a `target`
# directory inside the live tree (`.cupcake/target/.cupcake`) is not a root.
scratch_root(resolved, path) if {
	slashed := slashed_token(resolved)
	before := substring(slashed, 0, indexof(slashed, slashed_path(path)))
	contains(concat("", [before, "/"]), "/target/")
}
