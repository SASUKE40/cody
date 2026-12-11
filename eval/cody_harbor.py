"""Harbor adapter for Cody.

Run from the repository root:

    PYTHONPATH=eval harbor run -d terminal-bench@2.1 \
        --agent-import-path cody_harbor:Cody \
        -m anthropic/claude-opus-5-5 --task-ids fix-git

The adapter uploads a static Linux build of Cody (see README) into the task
container, makes sure python3 is there, and runs Cody on the task instruction.
Cody's state directory is Harbor's agent log directory, so context.json,
trajectory.json (ATIF), trajectory.jsonl and summary.json come back with the
trial. Cody writes trajectory.json itself after every step, so Harbor and the
hub show the trajectory even when a trial is cut off by its timeout.
"""

import json
import os
import shlex
from pathlib import Path
from typing import Annotated, override

from pydantic import Field

from harbor.agents.capabilities import AgentCapabilities
from harbor.agents.installed.base import BaseInstalledAgent, with_prompt_template
from harbor.agents.options import Cli, InstalledAgentOptions
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext
from harbor.models.trajectories import Trajectory

REPO = Path(__file__).resolve().parent.parent
DEFAULT_BINARY = REPO / "target" / "x86_64-unknown-linux-musl" / "release" / "cody"
REMOTE_BINARY = "/installed-agent/cody"
FORWARDED_ENV = ("ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL")
# Hosts that reserve the ANTHROPIC_* names (e.g. Claude Code cloud environments)
# can pass Cody's credentials as CODY_ANTHROPIC_*; those win over the plain names.
OVERRIDE_PREFIX = "CODY_"


def forwarded_env() -> dict[str, str]:
    env = {}
    for name in FORWARDED_ENV:
        value = os.environ.get(OVERRIDE_PREFIX + name) or os.environ.get(name)
        if value:
            env[name] = value
    return env


class CodyOptions(InstalledAgentOptions):
    effort: Annotated[str | None, Cli("--effort")] = Field(
        default=None, description="low|medium|high|xhigh|max (Cody's default: high)."
    )
    max_tokens: Annotated[int | None, Cli("--max-tokens")] = Field(
        default=None, description="Max output tokens per turn."
    )
    max_turns: Annotated[int | None, Cli("--max-turns")] = Field(
        default=None, description="Stop after this many turns."
    )
    code_timeout: Annotated[int | None, Cli("--code-timeout")] = Field(
        default=None, description="Per-call timeout of the code tool, in seconds."
    )


class Cody(BaseInstalledAgent):
    """Minimal Rust harness whose only tool runs Python."""

    options_model = CodyOptions
    capabilities = AgentCapabilities(atif=True)

    @staticmethod
    @override
    def name() -> str:
        return "cody"

    @override
    def get_version_command(self) -> str | None:
        return f"{REMOTE_BINARY} --version"

    @override
    async def install(self, environment: BaseEnvironment) -> None:
        binary = Path(os.environ.get("CODY_BINARY", DEFAULT_BINARY))
        if not binary.is_file():
            raise RuntimeError(
                f"Cody binary not found at {binary}. Build it with "
                "`CC_x86_64_unknown_linux_musl=gcc cargo build --release "
                "--target x86_64-unknown-linux-musl` or set CODY_BINARY."
            )
        await self.ensure_system_dependencies(environment, ("python3",))
        await environment.upload_file(binary, REMOTE_BINARY)
        await self.exec_as_root(environment, command=f"chmod 755 {REMOTE_BINARY}")

    def _model(self) -> str | None:
        if not self.model_name:
            return None
        return self.model_name.split("/", 1)[-1]

    @override
    @with_prompt_template
    async def run(
        self,
        instruction: str,
        environment: BaseEnvironment,
        context: AgentContext,
    ) -> None:
        env = forwarded_env()
        env.update(self._extra_env)
        if not ("ANTHROPIC_API_KEY" in env or "ANTHROPIC_AUTH_TOKEN" in env):
            raise RuntimeError(
                "Set ANTHROPIC_API_KEY or CODY_ANTHROPIC_API_KEY (or the AUTH_TOKEN variants) for Cody."
            )

        log_dir = self.environment_logs_dir.as_posix()
        flags = [f"--state-dir {shlex.quote(log_dir)}"]
        if model := self._model():
            flags.append(f"--model {shlex.quote(model)}")
        if extra := self.build_cli_flags():
            flags.append(extra)
        task_file = f"{log_dir}/task.md"
        await self.exec_as_root(environment, command=f"mkdir -p {shlex.quote(log_dir)}")
        await self._upload_config_text(
            environment, content=instruction, remote_path=task_file, filename="task.md"
        )
        command = (
            f"{REMOTE_BINARY} {' '.join(flags)} --task-file {shlex.quote(task_file)} "
            f"> {shlex.quote(log_dir)}/stdout.txt 2> {shlex.quote(log_dir)}/stderr.txt"
        )
        await self.exec_as_agent(environment, command=command, env=env)

    @override
    def populate_context_post_run(self, context: AgentContext) -> None:
        """Usage from the ATIF trajectory; it has running totals even if Cody was killed."""
        trajectory = self._trajectory()
        summary_path = self.logs_dir / "summary.json"
        summary = json.loads(summary_path.read_text()) if summary_path.is_file() else {}
        metrics = trajectory.final_metrics if trajectory else None
        if metrics is not None:
            context.n_input_tokens = metrics.total_prompt_tokens or 0
            context.n_cache_tokens = metrics.total_cached_tokens or 0
            context.n_output_tokens = metrics.total_completion_tokens or 0
            context.cost_usd = metrics.total_cost_usd
            extra = metrics.extra or {}
        elif summary:
            cache_read = summary.get("cache_read_input_tokens", 0)
            context.n_input_tokens = (
                summary.get("input_tokens", 0)
                + cache_read
                + summary.get("cache_creation_input_tokens", 0)
            )
            context.n_cache_tokens = cache_read
            context.n_output_tokens = summary.get("output_tokens", 0)
            context.cost_usd = summary.get("cost_usd")
            extra = summary
        else:
            return
        context.metadata = {
            "turns": extra.get("turns"),
            # Missing exit_reason with a trajectory means Cody never finished (e.g. timeout).
            "exit_reason": summary.get("exit_reason") or extra.get("exit_reason"),
            "elapsed_secs": summary.get("elapsed_secs") or extra.get("elapsed_secs"),
        }

    def _trajectory(self) -> Trajectory | None:
        path = self.logs_dir / "trajectory.json"
        if not path.is_file():
            return None
        try:
            return Trajectory.model_validate_json(path.read_text())
        except ValueError as exc:
            self.logger.warning(f"{path} is not a valid ATIF trajectory: {exc}")
            return None
