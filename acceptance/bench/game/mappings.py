"""Resolve only the diagnostic and input names used by the 1.21.1 test driver."""

from zipfile import ZipFile

# Methods include '(' to distinguish them from fields in Mojang's mapping.
MEMBERS = {
    "Util": "getNanos(",
    "client.gui.screens.LoadingOverlay": "reload",
    "server.packs.resources.ReloadInstance": "done(",
    "client.Minecraft": "getInstance( run( player options screen getOverlay( isPaused( pauseGame( stop( "
    "isGameLoadFinished( getSingleplayerServer( createWorldOpenFlows( getDebugOverlay( lastNanoTime",
    "client.gui.components.DebugScreenOverlay": "frameTimeLogger",
    "util.debugchart.LocalSampleLogger": "start samples size",
    "server.MinecraftServer": "getTickTimesNanos( getTickCount(",
    "client.Options": "keyJump keyUp",
    "client.KeyMapping": "setDown(",
    "world.entity.Entity": "getX( getZ( setYRot(",
    "client.gui.screens.Screen": "onClose(",
    "client.gui.screens.TitleScreen": "",
    "client.gui.screens.PauseScreen": "",
    "client.gui.screens.options.OptionsScreen": "",
    "client.gui.components.Button": "",
    "client.gui.components.AbstractWidget": "getMessage(",
    "client.gui.components.events.ContainerEventHandler": "children(",
    "client.gui.components.events.GuiEventListener": "mouseClicked(",
    "client.gui.layouts.LayoutElement": "getX( getY( getWidth( getHeight(",
    "client.gui.narration.NarratableEntry": "isActive(",
    "client.resources.language.I18n": "get(",
    "world.Difficulty": "NORMAL",
    "world.level.GameRules": "",
    "world.level.GameType": "SURVIVAL",
    "world.level.LevelSettings": "",
    "world.level.WorldDataConfiguration": "DEFAULT",
    "world.level.levelgen.WorldOptions": "",
    "world.level.levelgen.presets.WorldPresets": "createNormalWorldDimensions(",
    "core.RegistryAccess": "",
    "client.gui.screens.worldselection.WorldOpenFlows": "createFreshLevel(",
}


def bindings(mojang, intermediary=None):
    rows = mojang.read_text().splitlines()
    classes = dict(row[:-1].split(" -> ") for row in rows if row and row[0] not in " #")
    rename = {}
    if intermediary:
        with ZipFile(intermediary) as jar:
            for row in jar.read("mappings/mappings.tiny").decode().splitlines()[1:]:
                kind, owner, *parts = row.split()
                if kind == "CLASS":
                    rename[owner] = parts[0].replace("/", ".")
                else:
                    rename[owner, parts[1], parts[0] if kind == "METHOD" else None] = (
                        parts[2]
                    )

    def descriptor(t):
        if t.endswith("[]"):
            return "[" + descriptor(t[:-2])
        return {
            "int": "I",
            "boolean": "Z",
            "double": "D",
            "float": "F",
            "long": "J",
            "void": "V",
        }.get(t, "L" + classes.get(t, t).replace(".", "/") + ";")

    missing = {"net.minecraft." + k: set(v.split()) for k, v in MEMBERS.items()}
    result = {}
    owner = None
    for row in rows:
        if not row or row[0] == "#":
            continue
        if row[0] != " ":
            owner = row.split(" -> ")[0]
            if owner in missing:
                simple = owner.rsplit(".", 1)[1]
                result[simple] = rename.get(
                    classes[owner].replace(".", "/"), classes[owner]
                )
            continue
        if owner not in missing:
            continue
        ret, sig, _, obf = row.split()
        name, method, params = sig.partition("(")
        if name + method not in missing[owner]:
            continue
        if simple == "Entity" and name in ("getX", "getZ") and params != ")":
            continue
        desc = None
        if method:
            desc = (
                "("
                + "".join(descriptor(p) for p in params[:-1].split(",") if p)
                + ")"
                + descriptor(ret.split(":")[-1])
            )
        result[simple + "." + name] = (
            rename[classes[owner].replace(".", "/"), obf, desc] if intermediary else obf
        )
        missing[owner].remove(name + method)
    unresolved = {k: v for k, v in missing.items() if v}
    if unresolved:
        raise ValueError(unresolved)
    return result
