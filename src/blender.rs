use crate::convert::run_process;
use std::path::{Path, PathBuf};

fn py_path(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    serde_json::to_string(&normalized).unwrap_or_else(|_| "\"\"".into())
}

pub fn is_available(configured: &str) -> bool {
    let trimmed = configured.trim();
    !trimmed.is_empty() && Path::new(trimmed).is_file()
}

fn blender_exe(configured: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(configured.trim());
    if path.is_file() {
        return Ok(path);
    }
    Err(format!(
        "blender.exe not found at '{}' — set the Blender path in Settings",
        configured
    ))
}

fn run_script(blender: &Path, script: &Path, workdir: &Path) -> Result<String, String> {
    let args = vec![
        "--background".to_string(),
        "--python".to_string(),
        script.to_string_lossy().into_owned(),
    ];
    let (ok, stdout, stderr) = run_process(blender, &args, workdir, &[])?;
    if !ok {
        let detail = if stderr.trim().is_empty() { stdout } else { stderr };
        let detail: String = detail.trim().chars().rev().take(800).collect::<String>().chars().rev().collect();
        return Err(format!("blender exited with an error: {detail}"));
    }
    Ok(stdout)
}

/// Import the glTF into a fresh Blender scene and save it as a .blend.
pub fn gltf_to_blend(
    blender: &str,
    gltf: &Path,
    blend: &Path,
    workdir: &Path,
    log: &mut dyn FnMut(String),
) -> Result<(), String> {
    let exe = blender_exe(blender)?;
    if !gltf.is_file() {
        return Err(format!("glTF not found: {}", gltf.display()));
    }
    let script_path = workdir.join("temp_blender_import.py");
    let script = format!(
        r#"import bpy
import bmesh
from mathutils import Vector

gltf_file = {gltf}
blend_file = {blend}


def import_gltf(path):
    version = bpy.app.version_string
    if version.startswith('3.6'):
        bpy.ops.import_scene.gltf(
            filepath=path,
            filter_glob='*.glb;*.gltf',
            loglevel=0,
            import_pack_images=True,
            merge_vertices=True,
            import_shading='NORMALS',
            bone_heuristic='FORTUNE',
            guess_original_bind_pose=False,
            export_import_convert_lighting_mode='SPEC'
        )
    else:
        bpy.ops.import_scene.gltf(
            filepath=path,
            import_pack_images=True,
            merge_vertices=True,
            import_shading='NORMALS',
            guess_original_bind_pose=False,
            bone_heuristic='FORTUNE',
            export_import_convert_lighting_mode='COMPAT',
            import_webp_texture=False
        )


def remove_loose_edges():
    removed = 0
    for obj in bpy.context.scene.objects:
        if obj.type != 'MESH' or obj.data is None or len(obj.data.polygons) == 0:
            continue
        if obj.data.users > 1:
            obj.data = obj.data.copy()
        mesh = bmesh.new()
        mesh.from_mesh(obj.data)
        loose = [e for e in mesh.edges if not e.link_faces]
        if loose:
            bmesh.ops.delete(mesh, geom=loose, context='EDGES')
            mesh.to_mesh(obj.data)
            obj.data.update()
            removed += len(loose)
        mesh.free()
    if removed:
        print('Removed %d loose edge(s)' % removed)


def repair_mirrored_meshes():
    repaired = 0
    for obj in bpy.context.scene.objects:
        if obj.type != 'MESH' or obj.data is None:
            continue
        try:
            if obj.matrix_world.to_3x3().determinant() >= -1e-8:
                continue
            if obj.data.users > 1:
                obj.data = obj.data.copy()
            mesh = bmesh.new()
            mesh.from_mesh(obj.data)
            bmesh.ops.reverse_faces(mesh, faces=list(mesh.faces))
            mesh.to_mesh(obj.data)
            mesh.free()
            obj.data.update()
            repaired += 1
        except Exception as error:
            print('Winding repair skipped for %s: %s' % (obj.name, error))
    print('Turned %d inside-out mesh part(s) the right way round' % repaired)


def setup_studio_scene():
    # Same preset as the ModHUB converter: lights + world + EEVEE effects.
    scene = bpy.context.scene
    try:
        scene.render.engine = 'BLENDER_EEVEE'
    except Exception:
        pass
    if hasattr(scene, 'eevee'):
        for attr, value in (('use_bloom', True), ('use_ssr', True),
                            ('use_ssr_refraction', True), ('use_gtao', True)):
            try:
                setattr(scene.eevee, attr, value)
            except Exception:
                pass
    try:
        scene.view_settings.view_transform = 'Standard'
    except Exception:
        pass

    world = bpy.data.worlds.new('Studio')
    scene.world = world
    world.use_nodes = True
    background = next((n for n in world.node_tree.nodes if n.type == 'BACKGROUND'), None)
    if background is not None:
        background.inputs[0].default_value = (0.55, 0.6, 0.65, 1.0)
        background.inputs[1].default_value = 1.0

    for name, rotation, energy in (('Key', (0.6, 0.1, 0.8), 3.0),
                                   ('Fill', (-0.6, -0.2, 0.5), 1.2),
                                   ('Rim', (1.2, 0.0, -0.5), 2.0)):
        light_data = bpy.data.lights.new(name, 'SUN')
        light_data.energy = energy
        light = bpy.data.objects.new(name, light_data)
        scene.collection.objects.link(light)
        light.rotation_euler = Vector(rotation)

    for material in bpy.data.materials:
        method = getattr(material, 'surface_render_method', None)
        blend = getattr(material, 'blend_method', None)
        color_alpha = getattr(material, 'diffuse_color', (1.0, 1.0, 1.0, 1.0))[3]
        is_glass = any(word in material.name.lower() for word in ('glass', 'transparent', 'translucent', 'cornea'))
        alpha_linked = False
        low_const_alpha = False
        high_emission = False
        if material.node_tree:
            for node in material.node_tree.nodes:
                if node.type == 'BSDF_PRINCIPLED':
                    alpha_in = node.inputs.get('Alpha')
                    em_str = node.inputs.get('Emission Strength')
                    if alpha_in:
                        alpha_linked = alpha_in.is_linked
                        if not alpha_in.is_linked and alpha_in.default_value < 0.5:
                            low_const_alpha = True
                    if em_str and em_str.default_value > 1.0:
                        high_emission = True
        use_blended = is_glass or low_const_alpha or (alpha_linked and high_emission) or (color_alpha < 0.999 and not alpha_linked)
        if use_blended:
            try:
                if hasattr(material, 'surface_render_method'):
                    material.surface_render_method = 'BLENDED'
            except Exception:
                pass
            if is_glass or low_const_alpha:
                for attr in ('use_raytrace_refraction', 'use_screen_refraction'):
                    try:
                        setattr(material, attr, True)
                    except Exception:
                        pass
                try:
                    if getattr(material, 'refraction_depth', 0.0) <= 0.0:
                        material.refraction_depth = 0.1
                except Exception:
                    pass
        elif method == 'BLENDED' or blend == 'BLEND' or alpha_linked:
            # Prefer DITHERED for layered hair/fur/foliage/decals so concentric alpha sorts cleanly.
            try:
                if hasattr(material, 'surface_render_method'):
                    material.surface_render_method = 'DITHERED'
            except Exception:
                pass

    for screen in bpy.data.screens:
        for area in screen.areas:
            if area.type == 'VIEW_3D':
                for space in area.spaces:
                    if space.type == 'VIEW_3D':
                        space.shading.type = 'MATERIAL'

    try:
        if hasattr(scene, 'compositing_node_group'):
            tree = bpy.data.node_groups.new('Fetch3D Studio Glow', 'CompositorNodeTree')
            tree.interface.new_socket(name='Image', in_out='INPUT', socket_type='NodeSocketColor')
            tree.interface.new_socket(name='Image', in_out='OUTPUT', socket_type='NodeSocketColor')
            source = tree.nodes.new('NodeGroupInput')
            output = tree.nodes.new('NodeGroupOutput')
            glare = tree.nodes.new('CompositorNodeGlare')
            glare.inputs['Type'].default_value = 'Fog Glow'
            glare.inputs['Quality'].default_value = 'High'
            glare.inputs['Threshold'].default_value = 1.2
            glare.inputs['Size'].default_value = 0.5
            tree.links.new(source.outputs['Image'], glare.inputs['Image'])
            tree.links.new(glare.outputs['Image'], output.inputs['Image'])
            scene.compositing_node_group = tree
        else:
            scene.use_nodes = True
            tree = scene.node_tree
            tree.nodes.clear()
            source = tree.nodes.new('CompositorNodeRLayers')
            output = tree.nodes.new('CompositorNodeComposite')
            glare = tree.nodes.new('CompositorNodeGlare')
            glare.glare_type = 'FOG_GLOW'
            glare.quality = 'HIGH'
            glare.threshold = 1.2
            tree.links.new(source.outputs['Image'], glare.inputs['Image'])
            tree.links.new(glare.outputs['Image'], output.inputs['Image'])
        if hasattr(scene.render, 'use_compositing'):
            scene.render.use_compositing = True
    except Exception as error:
        print('Studio glow setup skipped:', error)


bpy.ops.object.select_all(action='DESELECT')
for obj_name in ['Cube', 'Camera', 'Light']:
    obj = bpy.data.objects.get(obj_name)
    if obj is not None:
        obj.select_set(True)
bpy.ops.object.delete(use_global=False)

import_gltf(gltf_file)
remove_loose_edges()
repair_mirrored_meshes()
try:
    setup_studio_scene()
except Exception as error:
    print('Studio preset skipped:', error)
bpy.ops.wm.save_as_mainfile(filepath=blend_file)
print('FETCH3D_IMPORT_OK')
"#,
        gltf = py_path(gltf),
        blend = py_path(blend)
    );
    std::fs::write(&script_path, script)
        .map_err(|e| format!("cannot write {}: {e}", script_path.display()))?;
    log("Importing glTF into Blender...".into());
    let result = run_script(&exe, &script_path, workdir);
    let _ = std::fs::remove_file(&script_path);
    let stdout = result?;
    if !stdout.contains("FETCH3D_IMPORT_OK") {
        let tail: String = stdout
            .trim()
            .chars()
            .rev()
            .take(600)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!(
            "Blender did not report a finished import: {tail}"
        ));
    }
    if !blend.is_file() {
        return Err(format!(
            "Blender ran but produced no .blend at {}",
            blend.display()
        ));
    }
    log(format!(
        "Blend file created: {} ({} bytes)",
        blend
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        std::fs::metadata(blend).map(|m| m.len()).unwrap_or(0)
    ));
    Ok(())
}

/// Export an existing .blend to obj / gltf (GLB) / fbx through Blender.
pub fn blend_export(
    blender: &str,
    blend: &Path,
    output: &Path,
    kind: &str,
    workdir: &Path,
    log: &mut dyn FnMut(String),
) -> Result<(), String> {
    let exe = blender_exe(blender)?;
    if !blend.is_file() {
        return Err(format!(".blend not found: {}", blend.display()));
    }
    // Blender forces the extension of its own format onto `filepath`: a GLB
    // export aimed at `model.gltf` silently lands as `model.glb`, which made the
    // existence check fail. Each kind therefore gets its own real extension and
    // the result is renamed onto the requested path afterwards.
    let forced_ext = match kind {
        "obj" => "obj",
        "gltf" => "gltf",
        "glb" => "glb",
        "fbx" => "fbx",
        other => return Err(format!("unsupported export format: {other}")),
    };
    let write_path = if output.extension().map(|e| e.eq_ignore_ascii_case(forced_ext)).unwrap_or(false) {
        output.to_path_buf()
    } else {
        output.with_extension(forced_ext)
    };
    let output = &write_path;
    let export_call = match kind {
        "obj" => r#"try:
    bpy.ops.export_scene.obj(filepath=output_file)
except AttributeError:
    bpy.ops.wm.obj_export(filepath=output_file)"#,
        // `.gltf` is the JSON form: geometry in a sibling .bin, images in `textures/`.
        "gltf" => r#"bpy.ops.export_scene.gltf(
    filepath=output_file,
    export_format='GLTF_SEPARATE',
    export_texture_dir='textures',
    export_yup=True,
    export_animations=True
)"#,
        "glb" => r#"bpy.ops.export_scene.gltf(
    filepath=output_file,
    export_format='GLB',
    export_yup=True,
    export_animations=True
)"#,
        "fbx" => r#"bpy.ops.export_scene.fbx(
    filepath=output_file,
    use_selection=False,
    add_leaf_bones=False,
    bake_anim=True,
    bake_anim_use_all_bones=True,
    bake_anim_use_nla_strips=False,
    bake_anim_use_all_actions=True,
    bake_anim_force_startend_keying=True,
    path_mode='COPY',
    embed_textures=True
)"#,
        other => return Err(format!("unsupported export format: {other}")),
    };
    let script_path = workdir.join(format!("temp_blender_export_{kind}.py"));
    let script = format!(
        r#"import bpy

blend_file = {blend}
output_file = {output}

bpy.ops.wm.open_mainfile(filepath=blend_file)
{export_call}
print('FETCH3D_EXPORT_OK')
"#,
        blend = py_path(blend),
        output = py_path(output),
        export_call = export_call
    );
    std::fs::write(&script_path, script)
        .map_err(|e| format!("cannot write {}: {e}", script_path.display()))?;
    log(format!("Exporting {} -> {} via Blender", blend
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default(), kind));
    let result = run_script(&exe, &script_path, workdir);
    let _ = std::fs::remove_file(&script_path);
    let stdout = result?;
    if !stdout.contains("FETCH3D_EXPORT_OK") {
        let tail: String = stdout
            .trim()
            .chars()
            .rev()
            .take(600)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!(
            "Blender did not report a finished {kind} export: {tail}"
        ));
    }
    if !output.is_file() {
        return Err(format!(
            "Blender export produced no file at {}",
            output.display()
        ));
    }
    log(format!(
        "Export complete: {} ({} bytes)",
        output
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        std::fs::metadata(output).map(|m| m.len()).unwrap_or(0)
    ));
    Ok(())
}
