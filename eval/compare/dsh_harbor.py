"""Harbor adapter for DeepSeek Harness (deepseek-ai/deepseek-harness), sdk-minimal profile.

    PYTHONPATH=eval/compare harbor run ... --agent-import-path dsh_harbor:DeepSeekHarnessAgent \
        -m anthropic/claude-opus-5-5      # Claude, through the harness's pi-ai plugin
        -m deepseek/deepseek-v4-pro       # DeepSeek, through the default adapter

Claude needs ANTHROPIC_API_KEY (or CODY_ANTHROPIC_API_KEY). DeepSeek needs
DEEPSEEK_API_KEY (and DEEPSEEK_BASE_URL if you use a proxy). The adapter stops
the upload of session logs to DeepSeek.

After the run, the adapter converts the session log
(dsh-home/sessions/**/session.v4.jsonl) to an ATIF trajectory, trajectory.json,
so Harbor and the hub show each step.
"""

import json
import os
import shlex
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, override

from harbor.agents.capabilities import AgentCapabilities
from harbor.agents.installed.base import BaseInstalledAgent, with_prompt_template
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext
from harbor.models.trajectories import (
    Agent,
    FinalMetrics,
    Metrics,
    Observation,
    ObservationResult,
    Step,
    ToolCall,
    Trajectory,
)
from harbor.utils.trajectory_utils import format_trajectory_json

VENV = "/installed-agent/dsh-venv"

NO_LOG_UPLOAD = """- id: session-log-deepseek
  config:
    enabled: false
"""

# Route requests for the "anthropic" provider through pi-ai.
ANTHROPIC_ROUTE = """- insert:
    - id: llm-pi-ai
      name: '@deepseek-ai/dsh-llm-pi-ai'
      config:
        providers:
          anthropic:
            apiKeyEnv: ANTHROPIC_API_KEY
            models:
              - id: {model}
"""

# USD per million tokens: input, output, cache write, cache read.
PRICES = {"claude-opus-5-5": (4.0, 20.0, 5.0, 0.20)}

RUNNER = r"""
import json, os, sys, time
from deepseek_harness import DeepSeekHarness
log_dir, provider, model, effort = sys.argv[1:5]
patches = tuple(os.path.join(log_dir, p) for p in sys.argv[5:])
prompt = open(os.path.join(log_dir, "task.md")).read()
kw = dict(provider=provider, model=model, cwd=os.getcwd(),
          dsh_home=os.path.join(log_dir, "dsh-home"), profile="sdk-minimal", patches=patches)
if effort:
    kw["reasoning_effort"] = effort
t0 = time.time()
with DeepSeekHarness(**kw) as h:
    r = h.run(prompt, session_id="harbor")
json.dump({"finish_reason": r.finish_reason, "final_response": r.final_response,
           "elapsed_s": time.time() - t0}, open(os.path.join(log_dir, "dsh-result.json"), "w"), indent=1)
print(r.final_response)
"""


def read_session(logs_dir: Path) -> list[dict[str, Any]]:
    """All events of the root session log, in order."""
    events: list[dict[str, Any]] = []
    for path in sorted((logs_dir / "dsh-home" / "sessions").glob("**/session*.jsonl")):
        for line in path.read_text().splitlines():
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                continue
            if isinstance(event, dict):
                events.append(event)
    return events


def _timestamp(event: dict[str, Any]) -> str | None:
    ms = event.get("time") or event.get("createdAt")
    if not isinstance(ms, (int, float)):
        return None
    return datetime.fromtimestamp(ms / 1000, timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def _text(content: Any) -> str:
    """Text of a DSH content list; other blocks (for example images) become a short marker."""
    if isinstance(content, str):
        return content
    parts = []
    for block in content if isinstance(content, list) else []:
        if not isinstance(block, dict):
            continue
        if block.get("type") == "text":
            parts.append(str(block.get("text") or ""))
        else:
            parts.append(f"[{block.get('type')}]")
    return "\n".join(parts)


def _metrics(usage: dict[str, Any], price: tuple[float, float, float, float] | None) -> Metrics:
    inp, out = usage.get("inputTokens", 0), usage.get("outputTokens", 0)
    write, read = usage.get("cacheWriteTokens", 0), usage.get("cacheReadTokens", 0)
    cost = None
    if price:
        pi, po, pw, pr = price
        cost = (inp * pi + out * po + write * pw + read * pr) / 1e6
    return Metrics(
        prompt_tokens=inp + write + read,
        completion_tokens=out,
        cached_tokens=read,
        cost_usd=cost,
        extra={"input_tokens": inp, "cache_write_tokens": write, "cache_read_tokens": read},
    )


def session_to_trajectory(
    events: list[dict[str, Any]],
    agent_name: str,
    version: str,
    model_name: str,
    price: tuple[float, float, float, float] | None,
) -> Trajectory | None:
    """Convert DSH session events to ATIF.

    One agent step per assistant/message (one model call). Tool results go in
    the observation of the step that called the tool. System prompts, user
    messages (with the system reminders that DSH adds) and errors become
    system or user steps.
    """
    session_id = "harbor"
    tool_definitions: list[dict[str, Any]] | None = None
    steps: list[Step] = []
    by_call: dict[str, Step] = {}
    seen_messages: set[str] = set()
    totals = {"inp": 0, "out": 0, "write": 0, "read": 0, "cost": 0.0, "calls": 0}
    finish: dict[str, Any] | None = None

    def add(**kw: Any) -> Step:
        step = Step(step_id=len(steps) + 1, **kw)
        steps.append(step)
        return step

    for event in events:
        kind = event.get("type")
        data = event.get("data") if isinstance(event.get("data"), dict) else {}
        ts = _timestamp(event)
        if kind == "session":
            session_id = str(event.get("id") or session_id)
        elif kind == "request/header" and tool_definitions is None:
            tools = (data.get("header") or {}).get("tools") or []
            tool_definitions = [
                {"type": "function", "function": {k: t.get(k) for k in ("name", "description", "parameters")}}
                for t in tools
                if isinstance(t, dict)
            ]
        elif kind in ("system/message", "user/message"):
            message = data.get("message") if kind == "system/message" else data
            if not isinstance(message, dict):
                continue
            # The same message can come again when DSH rebuilds its context; keep the first one.
            mid = message.get("id")
            if mid in seen_messages:
                continue
            if mid:
                seen_messages.add(mid)
            source = "system" if kind == "system/message" else "user"
            add(timestamp=ts, source=source, message=_text(message.get("content")))
        elif kind == "assistant/message":
            message = data.get("message") or {}
            text, reasoning, calls = [], [], []
            for block in message.get("content") or []:
                if not isinstance(block, dict):
                    continue
                if block.get("type") == "text":
                    text.append(str(block.get("text") or ""))
                elif block.get("type") == "reasoning":
                    reasoning.append(str(block.get("text") or ""))
                elif block.get("type") == "tool-call":
                    args = block.get("arguments")
                    if isinstance(args, str):
                        try:
                            args = json.loads(args) if args.strip() else {}
                        except json.JSONDecodeError:
                            args = {"raw": args}
                    if not isinstance(args, dict):
                        args = {"value": args}
                    calls.append(
                        ToolCall(
                            tool_call_id=str(block.get("id")), function_name=str(block.get("name")), arguments=args
                        )
                    )
            src = message.get("source") or {}
            response = (src.get("replayState") or {}).get("response") or {}
            usage = data.get("usage") or {}
            metrics = _metrics(usage, price) if usage else None
            if usage:
                totals["inp"] += usage.get("inputTokens", 0)
                totals["out"] += usage.get("outputTokens", 0)
                totals["write"] += usage.get("cacheWriteTokens", 0)
                totals["read"] += usage.get("cacheReadTokens", 0)
                totals["cost"] += metrics.cost_usd or 0.0
            totals["calls"] += 1
            model = src.get("model")
            step = add(
                timestamp=ts,
                source="agent",
                model_name=f"{src.get('provider')}/{model}" if src.get("provider") and model else model_name,
                reasoning_effort=response.get("providerThinkingLevel"),
                message="\n".join(text).strip(),
                reasoning_content="\n".join(reasoning).strip() or None,
                tool_calls=calls or None,
                observation=Observation(results=[]) if calls else None,
                metrics=metrics,
                llm_call_count=1,
                extra={
                    k: v
                    for k, v in {
                        "turn": data.get("turn"),
                        "dsh_step": data.get("step"),
                        "response_id": response.get("responseId"),
                        "stop_reason": response.get("stopReason"),
                    }.items()
                    if v is not None
                },
            )
            for call in calls:
                by_call[call.tool_call_id] = step
        elif kind == "tool/result":
            message = data.get("message") or {}
            call_id = message.get("toolCallId") or (message.get("source") or {}).get("callId")
            step = by_call.get(call_id)
            if step is None or step.observation is None:
                continue
            step.observation.results.append(
                ObservationResult(
                    source_call_id=call_id,
                    content=_text(message.get("content")),
                    extra={"is_error": True} if message.get("isError") else None,
                )
            )
        elif kind == "turn/end":
            finish = data.get("reason") if isinstance(data.get("reason"), dict) else None
            if finish and finish.get("kind") != "completed":
                add(timestamp=ts, source="system", message=f"Turn ended: {json.dumps(finish)}")
        elif isinstance(kind, str) and "error" in kind:
            add(timestamp=ts, source="system", message=f"{kind}: {json.dumps(data)}")

    if not steps:
        return None
    return Trajectory(
        schema_version="ATIF-v1.8",
        session_id=session_id,
        agent=Agent(name=agent_name, version=version, model_name=model_name, tool_definitions=tool_definitions or None),
        steps=steps,
        final_metrics=FinalMetrics(
            total_prompt_tokens=totals["inp"] + totals["write"] + totals["read"],
            total_completion_tokens=totals["out"],
            total_cached_tokens=totals["read"],
            total_cost_usd=totals["cost"] if price else None,
            total_steps=len(steps),
            extra={
                "turns": totals["calls"],
                "input_tokens": totals["inp"],
                "cache_write_tokens": totals["write"],
                "cache_read_tokens": totals["read"],
                "finish_reason": (finish or {}).get("kind"),
            },
        ),
    )


class DeepSeekHarnessAgent(BaseInstalledAgent):
    capabilities = AgentCapabilities(atif=True)

    @staticmethod
    @override
    def name() -> str:
        return "deepseek-harness"

    @override
    def get_version_command(self) -> str | None:
        return f"{VENV}/bin/python -c 'import importlib.metadata as m;print(m.version(\"deepseek-harness-sdk\"))'"

    @override
    async def install(self, environment: BaseEnvironment) -> None:
        await self.ensure_system_dependencies(environment, ("curl", "git"))
        await self.exec_as_root(
            environment,
            command=(
                "set -e; export UV_INSTALL_DIR=/installed-agent/bin; "
                "curl -LsSf https://astral.sh/uv/install.sh | sh; "
                f"/installed-agent/bin/uv venv {VENV} --python 3.12; "
                f"/installed-agent/bin/uv pip install --python {VENV}/bin/python deepseek-harness-sdk; "
                f"chmod -R a+rX /installed-agent {VENV}"
            ),
        )

    def _route(self) -> tuple[str, str]:
        provider, _, model = (self.model_name or "deepseek/deepseek-v4-pro").rpartition("/")
        return provider or "deepseek", model

    def _env(self, provider: str) -> dict[str, str]:
        env: dict[str, str] = {}
        if provider == "anthropic":
            key = os.environ.get("CODY_ANTHROPIC_API_KEY") or os.environ.get("ANTHROPIC_API_KEY")
            if key:
                env["ANTHROPIC_API_KEY"] = key
        else:
            env = {k: os.environ[k] for k in ("DEEPSEEK_API_KEY", "DEEPSEEK_BASE_URL") if os.environ.get(k)}
        env.update(self._extra_env)
        need = "ANTHROPIC_API_KEY" if provider == "anthropic" else "DEEPSEEK_API_KEY"
        if need not in env:
            raise RuntimeError(f"Set {need} for deepseek-harness.")
        return env

    @override
    @with_prompt_template
    async def run(self, instruction: str, environment: BaseEnvironment, context: AgentContext) -> None:
        provider, model = self._route()
        env = self._env(provider)
        log_dir = self.environment_logs_dir.as_posix()
        q = shlex.quote
        await self.exec_as_root(environment, command=f"mkdir -p {q(log_dir)} && chmod 777 {q(log_dir)}")
        files = {"task.md": instruction, "run_dsh.py": RUNNER, "no-log-upload.patch.yml": NO_LOG_UPLOAD}
        patches = ["no-log-upload.patch.yml"]
        if provider == "anthropic":
            files["anthropic.patch.yml"] = ANTHROPIC_ROUTE.format(model=model)
            patches.append("anthropic.patch.yml")
        for name, text in files.items():
            await self._upload_config_text(environment, content=text, remote_path=f"{log_dir}/{name}", filename=name)
        dsh_provider = "anthropic" if provider == "anthropic" else "deepseek-official"
        effort = os.environ.get("DSH_REASONING_EFFORT", "")
        command = (
            # The runtime is Node.js based; it reads extra CAs from NODE_EXTRA_CA_CERTS.
            '[ -n "$SSL_CERT_FILE" ] && export NODE_EXTRA_CA_CERTS="$SSL_CERT_FILE"; '
            f"{VENV}/bin/python {q(log_dir)}/run_dsh.py {q(log_dir)} {q(dsh_provider)} {q(model)} {q(effort)} "
            f"{' '.join(q(p) for p in patches)} > {q(log_dir)}/stdout.txt 2> {q(log_dir)}/stderr.txt"
        )
        await self.exec_as_agent(environment, command=command, env=env)

    @override
    def populate_context_post_run(self, context: AgentContext) -> None:
        """Write trajectory.json (ATIF) from the session log, and take tokens, cost and turns from it."""
        model = self._route()[1]
        trajectory = session_to_trajectory(
            read_session(self.logs_dir),
            self.name(),
            self.version() or "unknown",
            self.model_name or model,
            PRICES.get(model),
        )
        if trajectory is None:
            return
        (self.logs_dir / "trajectory.json").write_text(format_trajectory_json(trajectory.to_json_dict()))
        metrics = trajectory.final_metrics
        context.n_input_tokens = metrics.total_prompt_tokens
        context.n_cache_tokens = metrics.total_cached_tokens
        context.n_output_tokens = metrics.total_completion_tokens
        context.cost_usd = metrics.total_cost_usd
        extra = metrics.extra or {}
        context.metadata = {
            **(context.metadata or {}),
            "turns": extra.get("turns"),
            "finish_reason": extra.get("finish_reason"),
        }
