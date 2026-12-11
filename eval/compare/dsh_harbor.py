"""Harbor adapter for DeepSeek Harness (deepseek-ai/deepseek-harness), sdk-minimal profile.

    PYTHONPATH=eval/compare harbor run ... --agent-import-path dsh_harbor:DeepSeekHarnessAgent \
        -m anthropic/claude-opus-5-5      # Claude, through the harness's pi-ai plugin
        -m deepseek/deepseek-v4-pro       # DeepSeek, through the default adapter

Claude needs ANTHROPIC_API_KEY (or CODY_ANTHROPIC_API_KEY). DeepSeek needs
DEEPSEEK_API_KEY (and DEEPSEEK_BASE_URL if you use a proxy). The adapter stops
the upload of session logs to DeepSeek.
"""

import json
import os
import shlex
from typing import override

from harbor.agents.installed.base import BaseInstalledAgent, with_prompt_template
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext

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

RUNNER = r'''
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
'''


class DeepSeekHarnessAgent(BaseInstalledAgent):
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
        """Tokens, cost and turns from the session log (one assistant/message per model call)."""
        inp = out = write = read = turns = 0
        for path in (self.logs_dir / "dsh-home" / "sessions").glob("**/session*.jsonl"):
            for line in path.read_text().splitlines():
                try:
                    event = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if event.get("type") != "assistant/message":
                    continue
                turns += 1
                usage = (event.get("data") or {}).get("usage") or {}
                inp += usage.get("inputTokens", 0)
                out += usage.get("outputTokens", 0)
                write += usage.get("cacheWriteTokens", 0)
                read += usage.get("cacheReadTokens", 0)
        context.n_input_tokens = inp + write + read
        context.n_cache_tokens = read
        context.n_output_tokens = out
        price = PRICES.get(self._route()[1])
        if price:
            pi, po, pw, pr = price
            context.cost_usd = (inp * pi + out * po + write * pw + read * pr) / 1e6
        context.metadata = {**(context.metadata or {}), "turns": turns}
