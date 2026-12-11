"""Harbor adapter for DeepSeek Harness (deepseek-ai/deepseek-harness), sdk-minimal profile.

    PYTHONPATH=<dir of this file> harbor run -p <tb21>/tasks/fix-git \
        --agent-import-path dsh_harbor:DeepSeekHarnessAgent -m deepseek/deepseek-v4-pro ...

Needs DEEPSEEK_API_KEY (optional DEEPSEEK_BASE_URL). Session-log upload to DeepSeek is disabled.
"""

import json
import os
import shlex
from typing import override

from harbor.agents.installed.base import BaseInstalledAgent, with_prompt_template
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext

VENV = "/installed-agent/dsh-venv"
RUNNER = r'''
import json, os, sys, time
from deepseek_harness import DeepSeekHarness
log_dir, model, effort = sys.argv[1], sys.argv[2], sys.argv[3]
prompt = open(os.path.join(log_dir, "task.md")).read()
patch = os.path.join(log_dir, "no-log-upload.patch.yml")
open(patch, "w").write("- id: session-log-deepseek\n  config:\n    enabled: false\n")
t0 = time.time()
kw = dict(provider="deepseek-official", model=model, cwd=os.getcwd(),
          dsh_home=os.path.join(log_dir, "dsh-home"), profile="sdk-minimal", patches=(patch,))
if effort:
    kw["reasoning_effort"] = effort
def dump(o):
    try:
        return json.loads(json.dumps(o, default=lambda x: getattr(x, "__dict__", str(x))))
    except Exception:
        return str(o)
with DeepSeekHarness(**kw) as h:
    r = h.run(prompt, session_id="harbor")
out = {"finish_reason": r.finish_reason, "final_response": r.final_response,
       "elapsed_s": time.time() - t0, "events": dump(r.events), "notifications": dump(r.notifications)}
json.dump(out, open(os.path.join(log_dir, "dsh-result.json"), "w"), indent=1, default=str)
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

    @override
    @with_prompt_template
    async def run(self, instruction: str, environment: BaseEnvironment, context: AgentContext) -> None:
        env = {k: os.environ[k] for k in ("DEEPSEEK_API_KEY", "DEEPSEEK_BASE_URL") if os.environ.get(k)}
        env.update(self._extra_env)
        if "DEEPSEEK_API_KEY" not in env:
            raise RuntimeError("Set DEEPSEEK_API_KEY for deepseek-harness.")
        model = (self.model_name or "deepseek/deepseek-v4-pro").split("/", 1)[-1]
        effort = os.environ.get("DSH_REASONING_EFFORT", "")
        log_dir = self.environment_logs_dir.as_posix()
        await self.exec_as_root(environment, command=f"mkdir -p {shlex.quote(log_dir)} && chmod 777 {shlex.quote(log_dir)}")
        await self._upload_config_text(environment, content=instruction, remote_path=f"{log_dir}/task.md", filename="task.md")
        await self._upload_config_text(environment, content=RUNNER, remote_path=f"{log_dir}/run_dsh.py", filename="run_dsh.py")
        command = (
            '[ -n "$SSL_CERT_FILE" ] && export NODE_EXTRA_CA_CERTS="$SSL_CERT_FILE"; '
            f"{VENV}/bin/python {shlex.quote(log_dir)}/run_dsh.py {shlex.quote(log_dir)} "
            f"{shlex.quote(model)} {shlex.quote(effort)} > {shlex.quote(log_dir)}/stdout.txt 2> {shlex.quote(log_dir)}/stderr.txt"
        )
        await self.exec_as_agent(environment, command=command, env=env)

    @override
    def populate_context_post_run(self, context: AgentContext) -> None:
        path = self.logs_dir / "dsh-result.json"
        if not path.is_file():
            return
        data = json.loads(path.read_text())
        inp = out = cache = 0
        def walk(o):
            nonlocal inp, out, cache
            if isinstance(o, dict):
                u = o.get("usage")
                if isinstance(u, dict):
                    inp += int(u.get("prompt_tokens") or u.get("input_tokens") or u.get("input") or 0)
                    out += int(u.get("completion_tokens") or u.get("output_tokens") or u.get("output") or 0)
                    cache += int(u.get("prompt_cache_hit_tokens") or u.get("cacheRead") or 0)
                for v in o.values():
                    walk(v)
            elif isinstance(o, list):
                for v in o:
                    walk(v)
        walk(data.get("events"))
        context.n_input_tokens, context.n_output_tokens, context.n_cache_tokens = inp, out, cache
