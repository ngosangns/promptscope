"""Invented agent sessions for the UAT. Nothing here is copied from a real log."""

import json
import os
import unicodedata

VIETNAMESE = "Sửa lỗi đồng bộ dữ liệu người dùng khi mạng chậm"
LONG_TITLE = "Refactor the settings page so that every label wraps instead of being cut " * 3


def lines(rows):
    return "".join(json.dumps(row, ensure_ascii=False) + "\n" for row in rows)


def write(home, rel, text):
    path = os.path.join(home, rel)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    mode = "wb" if isinstance(text, bytes) else "w"
    with open(path, mode) as handle:
        handle.write(text)
    return path


def stamp(minute, second=0):
    return f"2026-12-25T10:{minute:02d}:{second:02d}.000Z"


def claude_rows(session, cwd, prompt, reply="Done.", tokens=(100, 900, 50)):
    base = {"sessionId": session, "cwd": cwd}
    return [
        dict(base, type="user", timestamp=stamp(0), message={"role": "user", "content": [{"type": "text", "text": prompt}]}),
        dict(base, type="assistant", timestamp=stamp(0, 3), message={
            "role": "assistant", "model": "claude-sonnet-4-5",
            "usage": {"input_tokens": tokens[0], "cache_read_input_tokens": tokens[1], "cache_creation_input_tokens": tokens[2]},
            "content": [
                {"type": "thinking", "thinking": "Look first."},
                {"type": "text", "text": reply},
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls"}},
                {"type": "tool_use", "id": "t2", "name": "mcp__context7__query-docs", "input": {"query": "x"}},
            ]}),
        dict(base, type="user", timestamp=stamp(0, 5), message={"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": "README.md"},
            {"type": "tool_result", "tool_use_id": "t2", "content": "not found", "is_error": True},
        ]}),
    ]


def claude(home, session, cwd, prompt, **kwargs):
    folder = cwd.strip("/").replace("/", "-") or "root"
    return write(home, f".claude/projects/-{folder}/{session}.jsonl", lines(claude_rows(session, cwd, prompt, **kwargs)))


def library(home, workspace):
    """One session per agent, plus the awkward ones.

    Returns the ids every surface must list with temporary and subagent sessions hidden.
    """
    os.makedirs(workspace, exist_ok=True)

    claude(home, "claude-vi", workspace, VIETNAMESE, reply="Đã sửa xong. Kiểm thử đều đạt.")
    claude(home, "claude-nfd", workspace, unicodedata.normalize("NFD", "Kiểm tra tiếng Việt dạng tách dấu"))
    claude(home, "claude-long", workspace, LONG_TITLE)

    write(home, ".codex/sessions/2026/12/25/rollout-1.jsonl", lines([
        {"timestamp": stamp(1), "type": "session_meta", "payload": {"id": "codex-1", "cwd": workspace, "model": "gpt-5-codex", "instructions": "You are Codex.", "source": "interactive"}},
        {"timestamp": stamp(1, 1), "type": "turn_context", "payload": {"model": "gpt-5-codex", "user_instructions": "Follow AGENTS.md.", "model_context_window": 272000, "tools": [{"name": "shell", "description": "Run a command"}]}},
        {"timestamp": stamp(1, 2), "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "fix the failing test"}]}},
        {"timestamp": stamp(1, 4), "type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Fixed."}]}},
        {"timestamp": stamp(1, 5), "type": "event_msg", "payload": {"type": "token_count", "info": {"last_token_usage": {"input_tokens": 2000, "cached_input_tokens": 1500, "output_tokens": 20}, "model_context_window": 272000}}},
    ]))

    skill = write(home, "skills/alpha-skill/SKILL.md", "---\nname: alpha-skill\n---\nRead the repo.\n")
    reminder = ("<system-reminder>\nThe following skills are available for use:\n\n- alpha-skill: Reads the repo.\n"
                f"  Absolute path: {skill}\n</system-reminder>")
    grok = ".grok/sessions/w/grok-1"
    write(home, f"{grok}/system_prompt.txt", "You are a test agent.\n\n<work_policy>\nFinish the task.\n</work_policy>\n")
    write(home, f"{grok}/tool_definitions.json", json.dumps([{"type": "function", "function": {"name": "read_file", "description": "Read", "parameters": {}}}]))
    write(home, f"{grok}/chat_history.jsonl", lines([
        {"type": "system", "content": "You are a test agent."},
        {"type": "user", "content": reminder, "synthetic_reason": "system_reminder"},
        {"type": "user", "content": "<user_query>summarise the repo</user_query>"},
        {"type": "assistant", "content": "Reading.", "tool_calls": [{"id": "c1", "name": "read_file", "arguments": json.dumps({"target_file": skill})}]},
        {"type": "tool_result", "tool_call_id": "c1", "content": "Read the repo."},
    ]))
    write(home, f"{grok}/summary.json", json.dumps({"info": {"id": "grok-1", "cwd": workspace}, "generated_title": "Summarise the repo", "current_model_id": "grok-4.7", "created_at": stamp(2), "updated_at": stamp(3)}))

    kiro = ".kiro/sessions/w/sess_kiro-ide-1"
    write(home, f"{kiro}/session.json", json.dumps({"id": "kiro-ide-1", "title": "Kiro IDE task", "workspacePaths": [workspace], "lastModifiedAt": stamp(4), "createdAt": stamp(4)}))
    write(home, f"{kiro}/messages.jsonl", lines([
        {"timestamp": stamp(4), "payload": {"type": "user", "content": "hello"}},
        {"timestamp": stamp(4, 2), "payload": {"type": "assistant", "content": "Hi."}},
    ]))

    write(home, ".kiro/sessions/cli/kiro-cli-1.json", json.dumps({"session_id": "kiro-cli-1", "cwd": workspace, "title": "Kiro CLI task", "created_at": stamp(5), "updated_at": stamp(5), "session_state": {}}))
    write(home, ".kiro/sessions/cli/kiro-cli-1.jsonl", lines([{"version": "v1", "kind": "Prompt", "data": {"content": [{"kind": "text", "data": "list the files"}], "meta": {"timestamp": 1798192800}}}]))

    for source, rel in (("pi", ".pi/agent/sessions"), ("omp", ".omp/agent/sessions")):
        write(home, f"{rel}/w/{source}-1.jsonl", lines([
            {"type": "session", "id": f"{source}-1", "cwd": workspace, "timestamp": stamp(6)},
            {"type": "title", "title": f"{source.upper()} task", "updatedAt": stamp(6)},
            {"type": "message", "timestamp": stamp(6), "message": {"role": "user", "content": "check the build"}},
            {"type": "message", "timestamp": stamp(6, 4), "message": {"role": "assistant", "content": [{"type": "text", "text": "Green."}], "usage": {"input": 1200, "output": 5}}},
        ]))

    write(home, ".local/share/devin/cli/transcripts/devin-1.json", json.dumps({"session_id": "devin-1", "agent": {"name": "devin", "model_name": "devin-2"}, "steps": [
        {"step_id": 1, "source": "system", "message": "You are Devin.", "timestamp": stamp(7)},
        {"step_id": 2, "source": "user", "message": "add a changelog", "timestamp": stamp(7, 1)},
        {"step_id": 3, "source": "agent", "message": "Added.", "timestamp": stamp(7, 9), "metrics": {"prompt_tokens": 800}},
    ]}))

    write(home, ".dsh/sessions/--w--/dsh-1/session.v4.jsonl", lines([
        {"type": "session", "version": 4, "id": "dsh-1", "cwd": workspace},
        {"type": "user/message", "data": {"source": {"kind": "user"}, "content": "explain the watcher"}, "time": stamp(8)},
        {"type": "turn/start", "data": {}, "time": stamp(8)},
        {"type": "assistant/message", "data": {"content": [{"type": "text", "text": "It follows FSEvents."}]}, "time": stamp(8, 3)},
    ]))

    write(home, ".cursor/projects/Users-uat-app/agent-transcripts/cursor-1/cursor-1.jsonl", lines([
        {"role": "user", "message": {"content": [{"type": "text", "text": "rename the flag"}]}},
        {"role": "assistant", "message": {"content": [{"type": "text", "text": "Renamed."}]}},
    ]))

    write(home, ".qoder/projects/-w/qoder-1.jsonl", lines([
        {"type": "user", "sessionId": "qoder-1", "cwd": workspace, "timestamp": stamp(9), "message": {"role": "user", "content": "tidy the imports"}},
        {"type": "assistant", "sessionId": "qoder-1", "timestamp": stamp(9, 2), "message": {"id": "m1", "role": "assistant", "content": [{"type": "text", "text": "Tidied."}]}},
    ]))

    # Hidden by default.
    claude(home, "claude-tmp", "/tmp/scratch", "throwaway question")
    # Claude Code gives a subagent's rows its parent's session id.
    folder = workspace.strip("/").replace("/", "-")
    write(home, f".claude/projects/-{folder}/claude-vi/subagents/agent-child.jsonl",
          lines([dict(row, isSidechain=True) for row in claude_rows("claude-vi", workspace, "a subagent's question")]))
    # A workspace folder that is gone.
    claude(home, "claude-gone", "/Users/uat/deleted-project", "work in a folder that was removed")

    return {
        "claude-code:claude-vi", "claude-code:claude-nfd", "claude-code:claude-long", "claude-code:claude-gone",
        "codex:codex-1", "grok:grok-1", "kiro-ide:kiro-ide-1", "kiro-cli:kiro-cli-1", "pi:pi-1", "omp:omp-1",
        "devin:devin-1", "dsh:dsh-1", "cursor:cursor-1", "qoder-cli:qoder-1",
    }


def damaged(home, workspace):
    """Logs a crash, a full disk or a bad byte could leave behind."""
    good = lines(claude_rows("claude-torn", workspace, "a session cut mid write")).encode()
    write(home, ".claude/projects/-d/claude-torn.jsonl", good + b'{"type":"assistant","message":{"content":[{"ty')

    rows = claude_rows("claude-badbyte", workspace, "a session with a bad byte in it")
    head = json.dumps({"type": "queue-operation", "sessionId": "claude-badbyte", "cwd": workspace}).encode() + b"\n"
    write(home, ".claude/projects/-d/claude-badbyte.jsonl", head + b'{"type":"progress","text":"\xff\xfe"}\n' + lines(rows).encode())

    write(home, ".claude/projects/-d/claude-nul.jsonl", b"\x00" * 4096)
    write(home, ".claude/projects/-d/claude-empty.jsonl", "")
    write(home, ".grok/sessions/w/grok-broken/summary.json", '{"info": {')
    write(home, ".local/share/devin/cli/transcripts/devin-broken.json", '{"session_id": "devin-broken", "steps": [' + " " * 40)


def huge(home, workspace, megabytes=60):
    """One long session with one very long line."""
    rows = claude_rows("claude-huge", workspace, "a very large session")
    rows[2]["message"]["content"][0]["content"] = "x" * (20 * 1024 * 1024)
    filler = claude_rows("claude-huge", workspace, "again " + "y" * 4000, reply="z" * 4000)
    text = lines(rows)
    block = lines(filler)
    text += block * max(0, (megabytes * 1024 * 1024 - len(text)) // len(block))
    write(home, ".claude/projects/-h/claude-huge.jsonl", text)


def many(home, workspace, count):
    for index in range(count):
        claude(home, f"claude-bulk-{index:04d}", f"{workspace}/project-{index % 60:02d}", f"bulk task number {index}")
