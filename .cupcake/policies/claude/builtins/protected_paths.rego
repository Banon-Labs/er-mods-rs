# METADATA
# scope: package
# title: Protected Paths - Builtin Policy
# authors: ["Cupcake Builtins"]
# custom:
#   severity: HIGH
#   id: BUILTIN-PROTECTED-PATHS
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Edit", "Write", "MultiEdit", "NotebookEdit", "Bash", "edit", "write", "multiedit", "notebookedit", "bash"]
package cupcake.policies.builtins.protected_paths

import data.cupcake.system.commands
import data.cupcake.system.paths
import rego.v1

# Block WRITE operations on protected paths (but allow reads)
# For regular tools (Edit, Write, NotebookEdit)
halt contains decision if {
	input.hook_event_name == "PreToolUse"

	# Check for SINGLE-file writing tools only
	single_file_tools := {"Edit", "Write", "NotebookEdit"}
	commands.is_any_tool(input, single_file_tools)

	# Get the file path from tool input
	# TOB-4 fix: Use canonical path (always provided by Rust preprocessing)
	file_path := input.resolved_file_path
	file_path != null

	# Check if path matches any protected path
	is_protected_path(file_path)

	# Get configured message from signals
	message := get_configured_message

	decision := {
		"rule_id": "BUILTIN-PROTECTED-PATHS",
		"reason": concat("", [message, " (", file_path, ")"]),
		"severity": "HIGH",
	}
}

# Block WRITE operations on protected paths - MultiEdit special handling
# MultiEdit has an array of edits, each with their own resolved_file_path
halt contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "MultiEdit")

	# Check each edit in the edits array
	some edit in input.tool_input.edits
	file_path := edit.resolved_file_path
	file_path != null

	# Check if THIS edit's path matches any protected path
	is_protected_path(file_path)

	# Get configured message from signals
	message := get_configured_message

	decision := {
		"rule_id": "BUILTIN-PROTECTED-PATHS",
		"reason": concat("", [message, " (", file_path, ")"]),
		"severity": "HIGH",
	}
}

# Block ALL Bash commands that reference protected paths UNLESS whitelisted
halt contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")

	# Get the command
	command := input.tool_input.command
	lower_cmd := lower(command)

	# Check if any protected path is mentioned in the command
	some protected_path in get_protected_paths
	contains_protected_reference(lower_cmd, protected_path)

	# ONLY allow if it's a whitelisted read operation
	not is_whitelisted_read_command(lower_cmd)

	message := get_configured_message

	decision := {
		"rule_id": "BUILTIN-PROTECTED-PATHS",
		"reason": concat("", [message, " (only read operations allowed)"]),
		"severity": "HIGH",
	}
}

# A destructive command on a parent of a protected path (`rm -rf /home/user/*` when
# `/home/user/.cupcake/` is protected). `affected_parent_directories` comes from the Rust
# preprocessor.
halt contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")

	# The preprocessor's list is advisory, so an independent destructive verb is required, and
	# only the command region (not heredoc payload) can carry a verb or an operand.
	command := lower(command_operand_region)
	parent_destructive_command_detected(command)
	affected_dirs := input.affected_parent_directories
	count(affected_dirs) > 0

	# Check if any protected path is a CHILD of an affected directory
	some raw_affected_dir in affected_dirs
	affected_dir := separator_trimmed_dir(raw_affected_dir)
	affected_dir_is_destructive_target(command, affected_dir)
	some protected_path in get_protected_paths
	protected_is_child_of_affected(protected_path, affected_dir)

	message := get_configured_message

	decision := {
		"rule_id": "BUILTIN-PROTECTED-PATHS-PARENT",
		"reason": concat("", [message, " (", protected_path, " would be affected by operation on ", affected_dir, ")"]),
		"severity": "HIGH",
	}
}

# A destructive command inside a shell wrapper payload (`bash -c "rm -rf /"`). The verb is not
# in the outer command position, and the preprocessor reads the payload as a path operand of
# `bash` (measured with `cupcake eval --debug-files`: `["<cwd>/rm -rf "]`, never `/`). So the
# endangered directory is derived here from the payload text, both sides bounded: payloads
# from commands.shell_payloads_deep (three levels), candidates from protected_path_ancestors
# (fixed by configuration: {"/", "/etc", "/System"} here).
#
# A quoted span is a payload only after a shell awaiting its program, so
# `git commit -m "...install... / ..."` produces none. Known open, failing open: an unreadable
# payload (`bash -c $CMD`) names no path, and failing closed would deny every `bash -c "$VAR"`.
halt contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")

	some payload in commands.shell_payloads_deep(input.tool_input.command)
	some segment in shell_command_segments(lower(payload))
	parent_destructive_command_detected(segment)

	some protected_path in get_protected_paths
	some endangered_dir in protected_path_ancestors(protected_path)
	segment_names_directory_operand(segment, endangered_dir)

	message := get_configured_message

	decision := {
		"rule_id": "BUILTIN-PROTECTED-PATHS-WRAPPER",
		"reason": concat("", [message, " (", protected_path, " would be affected by operation on ", endangered_dir, " inside a shell-wrapper payload)"]),
		"severity": "HIGH",
	}
}

# Block interpreter inline scripts (-c/-e flags) that mention protected paths
# This catches attacks like: python -c 'pathlib.Path("../my-favorite-file.txt").delete()'
halt contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")

	command := input.tool_input.command
	lower_cmd := lower(command)

	# Detect inline script execution with interpreters
	interpreters := ["python", "python3", "python2", "ruby", "perl", "node", "php"]
	some interp in interpreters
	regex.match(concat("", ["(^|\\s)", interp, "\\s+(-c|-e)\\s"]), lower_cmd)

	# The path-boundary matcher, so `.cupcake/system/...` is not `/System/` after case folding.
	some protected_path in get_protected_paths
	contains_protected_reference(lower_cmd, protected_path)

	message := get_configured_message

	decision := {
		"rule_id": "BUILTIN-PROTECTED-PATHS-SCRIPT",
		"reason": concat("", [message, " (inline script mentions '", protected_path, "')"]),
		"severity": "HIGH",
	}
}

# Extract file path from tool input
get_file_path_from_tool_input := path if {
	path := input.tool_input.file_path
} else := path if {
	path := input.tool_input.path
} else := path if {
	path := input.tool_input.notebook_path
} else := path if {
	# For MultiEdit, check if any edit targets a protected path
	# Return the first protected path found
	some edit in input.tool_input.edits
	path := edit.file_path
} else := ""

# Check if a path is protected
is_protected_path(path) if {
	protected_paths := get_protected_paths
	some protected_path in protected_paths
	path_matches(path, protected_path)
}

# Path matching logic (supports exact, directory prefix, filename, and glob patterns)
path_matches(path, pattern) if {
	# Exact match (case-insensitive)
	lower(path) == lower(pattern)
}

path_matches(path, pattern) if {
	# Filename match - pattern is just a filename (no path separators)
	# Matches if the canonical path ends with the filename
	not contains(pattern, "/")
	not contains(pattern, "\\")
	endswith(lower(path), concat("/", [lower(pattern)]))
}

path_matches(path, pattern) if {
	# Filename match for Windows paths
	not contains(pattern, "/")
	not contains(pattern, "\\")
	endswith(lower(path), concat("\\", [lower(pattern)]))
}

path_matches(path, pattern) if {
	# Directory prefix match - absolute pattern (starts with /)
	# Pattern: "/absolute/path/" matches "/absolute/path/file.txt"
	endswith(pattern, "/")
	startswith(pattern, "/")
	startswith(lower(path), lower(pattern))
}

path_matches(path, pattern) if {
	# Directory prefix match - relative pattern
	# Pattern: "src/legacy/" should match "/tmp/project/src/legacy/file.rs"
	# This handles canonical absolute paths against relative pattern configs
	endswith(pattern, "/")
	not startswith(pattern, "/")

	# Check if the pattern appears in the path as a directory component
	# We need to match "/src/legacy/" not just any "src/legacy/" substring
	contains(lower(path), concat("/", [lower(pattern)]))
}

path_matches(path, pattern) if {
	# Directory match without trailing slash - absolute pattern
	# If pattern is "/absolute/path/src/legacy", match "/absolute/path/src/legacy/file.js"
	not endswith(pattern, "/")
	startswith(pattern, "/")
	prefix := concat("", [lower(pattern), "/"])
	startswith(lower(path), prefix)
}

path_matches(path, pattern) if {
	# Directory match without trailing slash - relative pattern
	# If pattern is "src/legacy", match "/tmp/project/src/legacy/file.js"
	not endswith(pattern, "/")
	not startswith(pattern, "/")
	prefix := concat("/", [lower(pattern), "/"])
	contains(lower(path), prefix)
}

path_matches(path, pattern) if {
	# Glob pattern matching (simplified - just * wildcard for now)
	contains(pattern, "*")
	glob_match(lower(path), lower(pattern))
}

# Simple glob matching (supports * wildcard)
glob_match(path, pattern) if {
	# Convert glob pattern to regex: * becomes .*
	regex_pattern := replace(replace(pattern, ".", "\\."), "*", ".*")
	regex_pattern_anchored := concat("", ["^", regex_pattern, "$"])
	regex.match(regex_pattern_anchored, path)
}

# WHITELIST approach: Only these read operations are allowed on protected paths
is_whitelisted_read_command(cmd) if {
	# Exclude dangerous sed variants FIRST
	startswith(cmd, "sed -i") # In-place edit
	false # Explicitly reject
}

is_whitelisted_read_command(cmd) if {
	# Check if command starts with a safe read-only command
	safe_read_verbs := {
		"cat", # Read file contents
		"less", # Page through file
		"more", # Page through file
		"head", # Read first lines
		"tail", # Read last lines
		"grep", # Search in file
		"egrep", # Extended grep
		"fgrep", # Fixed string grep
		"zgrep", # Grep compressed files
		"wc", # Word/line count
		"file", # Determine file type
		"stat", # File statistics
		"ls", # List files
		"find", # Find files (read-only by default)
		"awk", # Text processing (without output redirect)
		"sed", # Stream editor (safe without -i flag)
		"sort", # Sort lines
		"uniq", # Filter unique lines
		"diff", # Compare files
		"cmp", # Compare files byte by byte
		"md5sum", # Calculate checksum
		"sha256sum", # Calculate checksum
		"hexdump", # Display in hex
		"strings", # Extract strings from binary
		"od", # Octal dump
	}

	commands.has_dangerous_verb(cmd, safe_read_verbs)

	# OPA evaluates every body of is_whitelisted_read_command, so the other body's rejection of
	# "sed -i" does not stop this one matching "sed". Preprocessing normalizes the whitespace.
	not startswith(cmd, "sed -i")

	# Ensure no output redirection
	not commands.has_output_redirect(cmd)
}

is_whitelisted_read_command(cmd) if {
	# Also allow piped commands that start with safe reads
	# e.g., "cat file.txt | grep pattern"
	contains(cmd, "|")
	parts := split(cmd, "|")
	first_part := trim_space(parts[0])

	# Check if first part starts with a safe command (avoid recursion)
	safe_read_verbs := {
		"cat", # Read file contents
		"less", # Page through file
		"more", # Page through file
		"head", # Read first lines
		"tail", # Read last lines
		"grep", # Search in file
		"wc", # Word/line count
		"file", # Determine file type
		"stat", # File statistics
		"ls", # List files
	}

	commands.has_dangerous_verb(first_part, safe_read_verbs)
}

# A known parent-directory mutator, the verb in command position so prose "install" or "cp"
# in a heredoc body or commit message is not one (see "Command position" in
# .cupcake/system/commands.rego). The preprocessor's list alone over-approximates to `/`.
# One set shared by the four uses, for the single combined regex.match.
destructive_parent_verbs := {"rm", "rmdir", "mv", "cp", "chmod", "chown", "chgrp", "rsync", "install", "truncate", "shred"}

parent_destructive_command_detected(cmd) if {
	commands.has_any_command_verb(cmd, destructive_parent_verbs)
}

parent_destructive_command_detected(cmd) if {
	commands.has_command_verb(cmd, "find")
	regex.match(`(^|[[:space:]])-(delete|exec|execdir)([[:space:]]|$)`, cmd)
}

# The preprocessor reads a variable cleanup path as `/`. Allowed: a mktemp file in a
# conventional variable, passed to a tool and removed with `rm -f` of that variable. Not when a
# destructive command names a literal absolute path or uses recursive rm.
safe_mktemp_file_parent_overapprox(cmd, affected_dir) if {
	affected_dir == "/"
	safe_mktemp_file_cleanup(cmd)
	not destructive_command_mentions_absolute_path(cmd)
	not regex.match(`(^|[[:space:];|&])rm[[:space:]]+-[[:alnum:]]*r`, cmd)
	not unsafe_parent_destructive_segment(cmd)
}

safe_mktemp_file_cleanup(cmd) if {
	some var in {"tmp", "tmp_body", "tmp_file"}
	contains(cmd, concat("", [var, "=$(mktemp)"]))
	contains(cmd, concat("", ["rm -f \"$", var, "\""]))
}

unsafe_parent_destructive_segment(cmd) if {
	some segment in shell_command_segments(cmd)
	commands.has_dangerous_verb(segment, destructive_parent_verbs)
	not safe_mktemp_rm_segment(segment)
}

safe_mktemp_rm_segment(segment) if {
	some var in {"tmp", "tmp_body", "tmp_file"}
	regex.match(concat("", [`^rm[[:space:]]+-f[[:space:]]+"\$`, var, `"$`]), segment)
}

shell_command_segments(cmd) := segments if {
	pipe_split := replace(cmd, "|", "\n")
	and_split := replace(pipe_split, "&&", "\n")
	or_split := replace(and_split, "||", "\n")
	semicolon_split := replace(or_split, ";", "\n")
	segments := [trim_space(segment) |
		some segment in split(semicolon_split, "\n")
		trim_space(segment) != ""
	]
}

destructive_command_mentions_absolute_path(cmd) if {
	pattern := concat("", [
		`(^|[[:space:];|&])(`, commands.verb_alternation(destructive_parent_verbs), `)`,
		`[[:space:]][^\n;|&]*[[:space:]]/`,
	])
	regex.match(pattern, cmd)
}

# The command's shell region: every line except heredoc payload, which is data. The opener
# line and anything after the terminator stay; an unterminated heredoc swallows the rest.
#
# Never fires in production (measured 2026-08-31 with `cupcake eval --debug-files`): the engine
# turns every newline into a space, so there is one line. It works under `opa test` and is kept
# as defence in depth; parent_destructive_command_detected relies on command position instead.
command_operand_region := region if {
	lines := split(input.tool_input.command, "\n")
	shell_lines := [line |
		some i, line in lines
		not line_is_heredoc_payload(lines, i)
	]
	region := concat("\n", shell_lines)
}

# Line `i` sits inside a heredoc body: some earlier line opened a heredoc whose
# tag has not appeared on its own line since.
line_is_heredoc_payload(lines, i) if {
	some s
	s < i
	tag := heredoc_tag(lines[s])
	not heredoc_terminated_between(lines, s, i, tag)
}

heredoc_terminated_between(lines, s, i, tag) if {
	some t
	t > s
	t < i
	trim_space(lines[t]) == tag
}

# Tag from `<<TAG`, `<<'TAG'`, `<<"TAG"` or `<<-TAG`.  Only the FIRST token after
# the operator is the tag: `<<'EOF' && git log ...` opens `EOF` and the rest of
# that line stays shell.
heredoc_tag(line) := tag if {
	parts := split(line, "<<")
	count(parts) > 1
	after := trim_left(parts[1], "-")
	tokens := split(trim_space(after), " ")
	tag := trim(tokens[0], "'\"")
	tag != ""
}

# The affected directory must be the real target of a destructive verb: the preprocessor
# over-approximates to `/`, which makes every protected path a child. One shell segment must
# carry both the verb and a path at or beneath `affected_dir`.
affected_dir_is_destructive_target(command, affected_dir) if {
	not safe_mktemp_file_parent_overapprox(command, affected_dir)
	some segment in shell_command_segments(command)
	commands.has_any_command_verb(segment, destructive_parent_verbs)
	segment_targets_affected_dir(segment, affected_dir)
}

# `find ... -delete/-exec` is destructive without one of the verbs above.
affected_dir_is_destructive_target(command, affected_dir) if {
	some segment in shell_command_segments(command)
	commands.has_command_verb(segment, "find")
	regex.match(`(^|[[:space:]])-(delete|exec|execdir)([[:space:]]|$)`, segment)
	segment_targets_affected_dir(segment, affected_dir)
}

# The segment names the affected directory itself, or something inside it.
segment_targets_affected_dir(segment, affected_dir) if {
	shell_path_reference_matches(lower(segment), lower(affected_dir))
}

segment_targets_affected_dir(segment, affected_dir) if {
	shell_path_prefix_reference_matches(lower(segment), lower(ensure_trailing_slash(affected_dir)))
}

# A configured protected path and every directory containing it: `/etc/` yields
# {"/", "/etc"}. Fixed by configuration, so the wrapper rule's candidates are bounded.
#
# Relative and `~` patterns yield nothing: the preprocessor reports `cp file ~` as `<cwd>/~`
# (measured 2026-08-31), so the unwrapped command is not protected either, and a wrapper is
# held to no stricter standard. A literal `~/.ssh` is caught by the reference rule.
protected_path_ancestors(protected_path) := ancestors if {
	startswith(protected_path, "/")
	parts := split(trim_right(protected_path, "/"), "/")
	ancestors := {dir |
		some i
		parts[i]
		dir := ancestor_at(parts, i)
	}
}

# Component 0 of an absolute path is the empty string before the leading slash,
# so the root has to be spelled; every deeper component is a plain join.
ancestor_at(_, i) := "/" if {
	i == 0
}

ancestor_at(parts, i) := dir if {
	i > 0
	dir := concat("/", array.slice(parts, 0, i + 1))
}

# The segment names `dir` itself as an operand, not something beneath it, or
# `rm -rf /home/x/scratch` would endanger `/etc` through the candidate `/`. A terminator must
# follow, so `/` matches `/`, `//`, `/*` and `"/"` but not `/home/...`. `*` is a terminator
# only here, for `rm -rf /*`.
segment_names_directory_operand(segment, dir) if {
	regex_dir := replace(lower(dir), ".", "\\.")
	regex.match(concat("", ["(^|[[:space:]\\\"'=:(])", regex_dir, "([[:space:]\\\"')/:;,&*]|$)"]), lower(segment))
}

# Check if command references a protected path
contains_protected_reference(cmd, protected_path) if {
	# Absolute protected paths need a shell/path boundary before the leading slash.
	# Otherwise a repo-relative path such as `.cupcake/system` falsely matches the
	# absolute protected path `/System/` after case folding.
	startswith(protected_path, "/")
	shell_path_prefix_reference_matches(cmd, lower(protected_path))
}

contains_protected_reference(cmd, protected_path) if {
	# Non-absolute patterns keep the historical substring behavior for entries such
	# as `~/.ssh/` or project-relative protected paths.
	not startswith(protected_path, "/")
	contains(cmd, lower(protected_path))
}

contains_protected_reference(cmd, protected_path) if {
	# Without trailing slash if it's a directory pattern.  Use path boundaries so
	# `/System/` still matches `/System` but not `.cupcake/system`.
	endswith(protected_path, "/")
	path_without_slash := substring(lower(protected_path), 0, count(protected_path) - 1)
	shell_path_reference_matches(cmd, path_without_slash)
}

shell_path_prefix_reference_matches(cmd, path) if {
	regex_path := replace(path, ".", "\\.")
	regex.match(concat("", ["(^|[[:space:]\\\"'=:(])", regex_path]), cmd)
}

shell_path_reference_matches(cmd, path) if {
	regex_path := replace(path, ".", "\\.")
	regex.match(concat("", ["(^|[[:space:]\\\"'=:(])", regex_path, "([[:space:]\\\"')/:;,&]|$)"]), cmd)
}

# Get configured message from builtin config
get_configured_message := msg if {
	# Direct access to builtin config (no signal execution needed)
	msg := input.builtin_config.protected_paths.message
} else := msg if {
	# Fallback to default if config not present
	msg := "This path is read-only and cannot be modified"
}

# Get list of protected paths from builtin config
get_protected_paths := paths if {
	# Direct access to builtin config (no signal execution needed)
	paths := input.builtin_config.protected_paths.paths
} else := paths if {
	# No paths configured - policy inactive
	paths := []
}

# The protected path lies inside the affected directory.
protected_is_child_of_affected(protected_path, affected_dir) if {
	# Normalize: ensure affected_dir ends with /
	affected_normalized := ensure_trailing_slash(affected_dir)

	# Check if protected path starts with the affected directory
	startswith(lower(protected_path), lower(affected_normalized))
}

protected_is_child_of_affected(protected_path, affected_dir) if {
	# Also check exact match (rm -rf /home/user/.cupcake)
	lower(protected_path) == lower(affected_dir)
}

protected_is_child_of_affected(protected_path, affected_dir) if {
	# Handle case where affected_dir is specified without trailing slash
	# but protected_path has it as a prefix
	not endswith(affected_dir, "/")
	prefix := concat("", [lower(affected_dir), "/"])
	startswith(lower(protected_path), prefix)
}

# A reported parent directory with a separator welded on: scripts/cupcake-hook.sh writes a
# newline as `; `, so the preprocessor reports `rm -rf /;` as `/;`, and `echo $(rm -rf /)` as
# `["<cwd>/$(rm", "/)"]` (measured 2026-08-31 through the real binary). Trimming can only make
# the rule fire more; an entry trimmed to nothing is dropped, since an empty prefix would make
# every protected path a child.
separator_trimmed_dir(dir) := trimmed if {
	trimmed := trim_right(dir, " \t\n;&|()")
	count(trimmed) > 0
}

# Helper to ensure path ends with /
ensure_trailing_slash(path) := result if {
	endswith(path, "/")
	result := path
} else := result if {
	result := concat("", [path, "/"])
}
