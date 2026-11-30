"""Inventory exact packaged versions and retained license/source metadata."""
import importlib.metadata
import json
import re
import subprocess
import sys
from pathlib import Path

root = Path(__file__).resolve().parents[1]
target = root / "release/MacBot-Portable/MacBot"
notices = target / "licenses"
notices.mkdir(parents=True, exist_ok=True)
engines = json.loads((root / "bootstrap/engines.json").read_text(encoding="utf-8"))
pinned_names = {match.group(1).lower().replace("_", "-")
                for match in re.finditer(r"^([A-Za-z0-9_.-]+)(?:==| @ )",
                                         (root / "bootstrap/requirements.txt").read_text(), re.MULTILINE)}
packages = []
for distribution in importlib.metadata.distributions(path=[str(Path(sys.executable).parents[1] / "Lib/site-packages")]):
    metadata = distribution.metadata
    if metadata["Name"].lower().replace("_", "-") not in pinned_names:
        continue
    packages.append({"package": metadata["Name"], "version": distribution.version,
                     "license": (metadata.get_all("License-Expression") or [""])[0] or (metadata.get_all("License") or [""])[0] or "See retained package notices",
                     "source_urls": metadata.get_all("Project-URL") or metadata.get_all("Home-page") or [""],
                     "license_files": [str(file) for file in (distribution.files or []) if "license" in str(file).lower() or "copying" in str(file).lower()]})
metadata = json.loads(subprocess.run(
    ["cargo", "metadata", "--format-version", "1", "--locked", "--manifest-path", str(root / "desktop/Cargo.toml")],
    check=True, capture_output=True, encoding="utf-8").stdout)
desktop = [{"package": crate["name"], "version": crate["version"], "license": crate.get("license") or "See crate notices",
            "source": crate.get("repository") or f"https://crates.io/crates/{crate['name']}"}
           for crate in metadata["packages"] if crate.get("source")]
versions = {item["name"].title(): item["version"] for item in engines["components"]}
notice = {"models": json.loads((root / "backend/model-manifest.json").read_text()),
          "chat_model": {"name": "MacBot 4B Q4_K_M GGUF", "license": "Apache-2.0", "source": "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF"},
          "downloaded_python_packages": sorted(packages, key=lambda value: value["package"].lower()), "desktop_crates": sorted(desktop, key=lambda value: value["package"]),
          "runtimes": {**versions, "Python": "3.11.16"},
          "notes": ["Engines, Python libraries and models are prepared on first launch and retain their own licenses.",
                    "Python libraries, including Kokoro and its espeak-ng phonemizer, are installed directly from their publishers on first launch; they are not bundled in this ZIP.",
                    "The bundled uv 0.12.21 preparation tool is MIT/Apache-2.0; its license texts are under bootstrap.",
                    "Python package license files are retained in runtime/python/Lib/site-packages; Rust crates are listed with their declared licenses.",
                    "Version and license metadata is an inventory, not a legal determination."]}
(notices / "THIRD-PARTY.json").write_text(json.dumps(notice, indent=2), encoding="utf-8")
(notices / "LICENSE").write_bytes((root / "LICENSE").read_bytes())
(notices / "LLAMA-MIT.txt").write_bytes((root / "bootstrap/LLAMA-MIT.txt").read_bytes())
(notices / "DIFFUSION-MIT.txt").write_bytes((root / "bootstrap/DIFFUSION-MIT.txt").read_bytes())
old_microsoft_notice = target / "MICROSOFT-RUNTIME.txt"
if old_microsoft_notice.is_file():
    old_microsoft_notice.replace(notices / old_microsoft_notice.name)
print(json.dumps({"python_packages": len(packages), "desktop_crates": len(desktop), "runtimes": versions}))
