# Installs PolyStrata's ready-made standard engine through PolyStrata's own signed updater.
# PolyStrata test-starts that engine with an installed model and may pick one that only runs on its other engine
# (strata-poly), so the test always fails. Such a model is left out here; PolyStrata then falls back to its own
# check for "no model installed". Signature and file checks are untouched.
# usage: python -c <this> <terminal folder> <backend>
import json
import os
import sys

root, backend = sys.argv[1], sys.argv[2]
sys.modules["_wmi"] = None  # as PolyStrata's strata.py does
sys.path.insert(0, root)
os.chdir(root)
os.environ["STRATA_COMPONENTS_DIR"] = os.path.join(root, "engine-feed")
os.environ["STRATA_ENGINE_BACKEND"] = backend
os.environ.pop("STRATA_NO_ACQUIRE", None)

from strata_control import updater  # noqa: E402

find = updater.discover_run_config


def for_this_engine(*args, **kwargs):
    found = find(*args, **kwargs)
    if found is None:
        return None
    exe = str(json.loads(found.read_text(encoding="utf-8-sig")).get("exe") or "")
    return None if exe.replace("\\", "/").rsplit("/", 1)[-1].lower().startswith("strata-poly") else found


updater.discover_run_config = for_this_engine

from strata_cli.cli import main  # noqa: E402

sys.argv = ["strata.py", "update", "--no-control", "--force"]
raise SystemExit(main())
