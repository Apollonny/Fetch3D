import sys
import bpy

argv = sys.argv
if "--" not in argv:
    raise RuntimeError("Eksik argümanlar: -- <input.glb> <output.blend>")
args = argv[argv.index("--") + 1:]
if len(args) < 2:
    raise RuntimeError("Eksik argümanlar: -- <input.glb> <output.blend>")

glb_path, blend_path = args[0], args[1]

bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.gltf(filepath=glb_path)

try:
    bpy.ops.file.pack_all()
except Exception as e:
    print(f"pack_all uyarısı: {e}")

# Prefer DITHERED over BLENDED in EEVEE so concentric alpha-blended layers
# (e.g. body under armor, layered hair cards) depth-sort accurately.
# Keep BLENDED for refractive/very-transparent shells and emissive glow planes
# so they render smoothly instead of stippled noise.
for mat in bpy.data.materials:
    if not hasattr(mat, "surface_render_method"):
        continue
    use_blended = False
    if mat.node_tree:
        for node in mat.node_tree.nodes:
            if node.type == "BSDF_PRINCIPLED":
                alpha_in = node.inputs.get("Alpha")
                em_str = node.inputs.get("Emission Strength")
                if alpha_in and not alpha_in.is_linked and alpha_in.default_value < 0.5:
                    use_blended = True
                elif alpha_in and alpha_in.is_linked and em_str and em_str.default_value > 1.0:
                    use_blended = True
    mat.surface_render_method = "BLENDED" if use_blended else "DITHERED"

for screen in bpy.data.screens:
    for area in screen.areas:
        if area.type == "VIEW_3D":
            for space in area.spaces:
                if space.type == "VIEW_3D":
                    space.shading.type = "MATERIAL"

bpy.ops.wm.save_as_mainfile(filepath=blend_path)
print(f"saved: {blend_path}")
