"""Codex on Claude, through a LiteLLM proxy in the task container.

Codex speaks only the OpenAI Responses API. LiteLLM translates it to the
Anthropic Messages API. The proxy listens on 127.0.0.1:4000 in the container.

    --agent-import-path codex_claude:CodexClaude -m openai/claude-opus-5-5 \
        --base-url http://127.0.0.1:4000/v1 --api-key-name CODEX_PROXY_KEY

Needs ANTHROPIC_API_KEY (or CODY_ANTHROPIC_API_KEY) on the host.
"""

import os
import shlex
from typing import override

from harbor.agents.installed.codex import Codex
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext

# The proxy only listens inside the task container, so this key is not a secret.
PROXY_KEY = "sk-litellm-proxy-in-task-container"
os.environ.setdefault("CODEX_PROXY_KEY", PROXY_KEY)

VENV = "/installed-agent/litellm"
PORT = 4000


def anthropic_key() -> str:
    key = os.environ.get("CODY_ANTHROPIC_API_KEY") or os.environ.get("ANTHROPIC_API_KEY")
    if not key:
        raise RuntimeError("Set ANTHROPIC_API_KEY or CODY_ANTHROPIC_API_KEY for the LiteLLM proxy.")
    return key


class CodexClaude(Codex):
    @staticmethod
    @override
    def name() -> str:
        return "codex"

    @override
    async def install(self, environment: BaseEnvironment) -> None:
        await super().install(environment)
        await self.exec_as_root(
            environment,
            command=(
                "set -e; export UV_INSTALL_DIR=/installed-agent/bin; "
                "curl -LsSf https://astral.sh/uv/install.sh | sh; "
                f"/installed-agent/bin/uv venv {VENV} --python 3.12; "
                f"/installed-agent/bin/uv pip install --python {VENV}/bin/python 'litellm[proxy]'; "
                f"chmod -R a+rX {VENV}"
            ),
        )

    @override
    async def run(self, instruction: str, environment: BaseEnvironment, context: AgentContext) -> None:
        model = (self.model_name or "openai/claude-opus-5-5").split("/", 1)[-1]
        log_dir = self.environment_logs_dir.as_posix()
        config = (
            "model_list:\n"
            f"  - model_name: {model}\n"
            "    litellm_params:\n"
            f"      model: anthropic/{model}\n"
            "      api_key: os.environ/ANTHROPIC_API_KEY\n"
            # Codex sends no cache_control. Add it, as Claude clients normally do.
            "      cache_control_injection_points:\n"
            "        - location: message\n"
            "          role: system\n"
            "        - location: message\n"
            "          index: -1\n"
            "litellm_settings:\n"
            "  drop_params: true\n"
        )
        await self.exec_as_root(environment, command=f"mkdir -p {shlex.quote(log_dir)}")
        await self._upload_config_text(
            environment, content=config, remote_path="/installed-agent/litellm.yaml", filename="litellm.yaml"
        )
        await self.exec_as_root(
            environment,
            env={"ANTHROPIC_API_KEY": anthropic_key(), "LITELLM_MASTER_KEY": PROXY_KEY},
            command=(
                f"nohup setsid {VENV}/bin/litellm --config /installed-agent/litellm.yaml "
                f"--host 127.0.0.1 --port {PORT} > {shlex.quote(log_dir)}/litellm.log 2>&1 < /dev/null & "
                f"for i in $(seq 1 90); do curl -sf http://127.0.0.1:{PORT}/health/liveliness >/dev/null && exit 0; sleep 2; done; "
                f"tail -20 {shlex.quote(log_dir)}/litellm.log; exit 1"
            ),
        )
        await super().run(instruction, environment, context)
