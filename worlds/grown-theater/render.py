"""Plain grey renders of a grown-theater glb with Blender (Cycles CPU, few samples, world light through the shell so ribs read by occlusion).

  blender -b -P render.py -- WORLD.glb OUTDIR PREFIX [--samples 48] [--res 1280x720] [--views front,corner,up,side]
Views: front = spawn at eye height toward the screen; corner = back right corner; up = straight up from the spawn
(image top = toward the screen); side = orthographic section from outside the right wall (right wall hidden).
"""
import sys, math
import bpy
from mathutils import Vector

argv = sys.argv[sys.argv.index("--") + 1:]
glb, outdir, prefix = argv[:3]
samples, res, views = 48, (1280, 720), ["front", "corner", "up", "side"]
for i, a in enumerate(argv):
    if a == "--samples": samples = int(argv[i + 1])
    if a == "--res": res = tuple(int(x) for x in argv[i + 1].split("x"))
    if a == "--views": views = argv[i + 1].split(",")

bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.gltf(filepath=glb)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.cycles.device = "CPU"
if "--gpu" in argv:  # OptiX/CUDA when this Blender has it (sayu); falls back to CPU
    prefs = bpy.context.preferences.addons["cycles"].preferences
    for kind in ("OPTIX", "CUDA"):
        try:
            prefs.compute_device_type = kind; prefs.get_devices()
            gpus = [d for d in prefs.devices if d.type == kind]
            if gpus:
                for d in prefs.devices: d.use = d.type == kind
                sc.cycles.device = "GPU"; print("cycles device", kind, [d.name for d in gpus]); break
        except Exception as e:
            print("no", kind, e)
sc.cycles.samples = samples
sc.cycles.use_denoising = True
sc.cycles.max_bounces = 3
sc.render.resolution_x, sc.render.resolution_y = res
sc.render.resolution_percentage = 100
sc.view_settings.view_transform = "Standard"
sc.view_settings.look = "None"
sc.display_settings.display_device = "sRGB"

for ob in list(bpy.data.objects):
    if ob.type == "LIGHT":
        bpy.data.objects.remove(ob)

# materials: matte principled; Screen = plain bright rectangle
for m in bpy.data.materials:
    m.use_nodes = True
    nt = m.node_tree
    out = next(n for n in nt.nodes if n.type == "OUTPUT_MATERIAL")
    for n in list(nt.nodes):
        if n.type != "OUTPUT_MATERIAL":
            nt.nodes.remove(n)
    base = m.diffuse_color
    if m.name.startswith("Screen"):
        e = nt.nodes.new("ShaderNodeEmission"); e.inputs["Color"].default_value = (1, 1, 1, 1); e.inputs["Strength"].default_value = 4.0
        nt.links.new(e.outputs[0], out.inputs["Surface"])
    else:
        d = nt.nodes.new("ShaderNodeBsdfDiffuse"); d.inputs["Color"].default_value = (base[0], base[1], base[2], 1)
        nt.links.new(d.outputs[0], out.inputs["Surface"])

shell = ("Floor", "Ceiling", "WallScreen", "WallBack", "WallLeft", "WallRight")
for ob in bpy.data.objects:
    if ob.name.split(".")[0] in shell:
        ob.visible_shadow = False  # the shell is seen but does not block the world light: ribs read by occlusion (AO-like)

w = bpy.data.worlds.new("w"); sc.world = w; w.use_nodes = True
bg = w.node_tree.nodes["Background"]; bg.inputs["Color"].default_value = (1, 1, 1, 1); bg.inputs["Strength"].default_value = 1.0

cam_d = bpy.data.cameras.new("cam"); cam = bpy.data.objects.new("cam", cam_d); sc.collection.objects.link(cam); sc.camera = cam


def bl(v):  # glTF (x, y up, z) -> Blender (x, -z, y up is z): the importer rotates the scene
    return Vector((v[0], -v[2], v[1]))


def look(loc, target, up=(0, 1, 0), hfov=85.0, ortho=None):
    cam.location = bl(loc)
    d = (bl(target) - bl(loc)).normalized()
    up = tuple(bl(up))
    cam.rotation_euler = d.to_track_quat("-Z", "Y").to_euler()
    if up != (0.0, 0.0, 1.0):  # explicit up: build the basis by hand
        z = -d; x = Vector(up).cross(z).normalized(); y = z.cross(x)
        from mathutils import Matrix
        m = Matrix(((x.x, y.x, z.x), (x.y, y.y, z.y), (x.z, y.z, z.z)))
        cam.rotation_euler = m.to_euler()
    cam_d.sensor_fit = "HORIZONTAL"
    if ortho:
        cam_d.type = "ORTHO"; cam_d.ortho_scale = ortho
    else:
        cam_d.type = "PERSP"; cam_d.angle = math.radians(hfov)
    cam_d.clip_end = 100


VIEWS = {
    "front": dict(loc=(0, 1.6, 0.0), target=(0, 1.9, -6), hfov=88),
    "corner": dict(loc=(2.9, 1.6, 5.4), target=(-0.8, 1.9, -3.0), hfov=88),
    "up": dict(loc=(0, 1.6, 0.0), target=(0, 3.6, 0.0), up=(0, 0, -1), hfov=110),
    "side": dict(loc=(14, 1.8, 0), target=(0, 1.8, 0), ortho=13.5),
}
for v in views:
    cfg = VIEWS[v]
    hide = [o for o in bpy.data.objects if v == "side" and o.name.split(".")[0] == "WallRight"]
    for o in hide: o.hide_render = True
    look(cfg["loc"], cfg["target"], cfg.get("up", (0, 1, 0)), cfg.get("hfov", 85), cfg.get("ortho"))
    for o in [o for o in bpy.data.objects if o.type == "LIGHT"]:
        bpy.data.objects.remove(o)
    if cfg.get("ortho"):
        ld = bpy.data.lights.new("sun", "SUN"); ld.energy = 2.5
        lo = bpy.data.objects.new("sun", ld); sc.collection.objects.link(lo); lo.rotation_euler = cam.rotation_euler
    else:  # a soft headlamp at the viewer: ribs read by shading and by their shadows on the shell
        ld = bpy.data.lights.new("lamp", "POINT"); ld.energy = 260; ld.shadow_soft_size = 0.35
        lo = bpy.data.objects.new("lamp", ld); sc.collection.objects.link(lo); lo.location = cam.location + Vector((0, 0, 0.0))
    sc.render.filepath = f"{outdir}/{prefix}-{v}.png"
    bpy.ops.render.render(write_still=True)
    for o in hide: o.hide_render = False
    print("rendered", sc.render.filepath)
