"""Derive the ARM9 dispatch tables from the same generated ABI as the script."""
from pathlib import Path
import re
import os

here = Path(__file__).resolve().parent
binding = here.parents[1] / "engine/dotnet/src/Ember.Scripting"
abi = (binding / "Native/Abi.g.cs").read_text()
versions = (binding / "Internal/Host.g.cs").read_text().split("KnownTableVersion(int slot)")[1].split("};")[0]
host = (here / "host.c").read_text() + (here / "hud.h").read_text()
enabled = {"Core", "Asset", "Render", "Audio"}
mode = os.environ.get("NDS_SCENE", "0")
if mode not in ("0", "1", "direct", "software"):
    raise ValueError("use NDS_SCENE=0, 1, direct or software")
scene = mode != "0"
if scene:
    enabled.add("Scene")
    host += (here / "scene.h").read_text()
net = os.environ.get("NDS_NET", "0")
resolver = os.environ.get("NDS_NET_RESOLVER", "0")
if net not in ("0", "1") or resolver not in ("0", "1"):
    raise ValueError("use NDS_NET=0 or 1 and NDS_NET_RESOLVER=0 or 1")
if net == "1":
    enabled |= {"Sync", "Instances"}
    host += (here.parents[1] / "crates/ember-nds-net/ember_nds_net.h").read_text()
if not re.search(r"public const uint Version = 18;", abi):
    raise ValueError("review ARM9 bindings for the new host ABI")
modules = re.findall(r"public (\w+)Api\* \w+;", abi.split("struct HostApi\n")[1].split("}")[0])
print(f"static const void *const api[] = {{(void*)18,(void*){8+4*len(modules)},")
slots = []
for slot, module in enumerate(modules):
    if module not in enabled:
        print("NULL,")
        continue
    version = int(re.search(rf"\b{slot} => (\d+)", versions)[1])
    fields = re.findall(r"public (?:delegate\* unmanaged<[^>]+>|nint) (\w+);",
                        abi.split(f"struct {module}Api\n")[1].split("}")[0])
    print(f"(const void *const[]){{(void*){version},(void*){8+4*len(fields)},")
    for field in fields:
        name = f"{module}_{field}"
        if field.startswith("Retired"):
            print("NULL,")
        elif re.search(rf"\b{name}\(", host):
            print(f"{name},")
        else:
            print(f"missing_{len(slots)},")
            slots.append(name)
    if len(fields) != abi.split(f"struct {module}Api\n")[1].split("}")[0].count("public ") - 2:
        raise ValueError(f"unrecognized field in {module}Api")
    print("},")
print("};")
defines = "#define NDS_SCENE 1\n" if scene else ""
if mode in ("1", "direct"):
    defines += "#define NDS_HARDWARE 1\n"
if mode == "direct":
    defines += "#define NDS_DIRECT 1\n"
if net == "1":
    defines += "#define NDS_NET 1\n"
    if resolver == "0":
        defines += "#define NDS_NET_NO_RESOLVER 1\n"
Path("missing.h").write_text(defines + "".join(
    f"static void missing_{i}(void) {{ unsupported({i+1}); }}\n" for i in range(len(slots))))
Path("missing.txt").write_text("".join(f"{i+1} {s}\n" for i, s in enumerate(slots)))
