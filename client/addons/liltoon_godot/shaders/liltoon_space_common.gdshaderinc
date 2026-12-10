// liltoon_space_common.gdshaderinc
//
// Shared semantic adapters for Unity/lilToon-to-Godot shader porting.
//
// Porting rules:
// - Treat raw Godot NORMAL, LIGHT, VIEW, VIEW_MATRIX, DIFFUSE_LIGHT, and
//   ALBEDO as renderer inputs/outputs, not as Unity/lilToon semantics.
//   New lilToon feature equations should go through named helpers below or
//   carry a nearby comment explaining the raw built-in use.
// - lilToon composes material color before handing it to the renderer. In
//   Godot light(), route already-composed lilToon colors through SPECULAR_LIGHT
//   unless the code intentionally wants Godot's post-light DIFFUSE_LIGHT *
//   ALBEDO multiply.
// - Use source_color for Unity color textures and color uniforms. Keep masks,
//   strength maps, vector data, and normal maps as data unless Unity samples
//   that texture as color.


vec2 lt_safe_normalize_2d(vec2 v) {
	float len = length(v);
	return len > 1e-5 ? v / len : vec2(0.0, 1.0);
}


// lilToon uses saturate(dot(L, N) * 0.5 + 0.5) for its half-Lambert ramps.
// Inputs must already be normalized Godot view-space vectors from light()
// after compatibility conversion such as _FlipNormal or OpenLit fallback
// direction handling.
float lt_half_lambert(vec3 normal_view, vec3 light_view) {
	return clamp(dot(normal_view, light_view) * 0.5 + 0.5, 0.0, 1.0);
}


// Compatibility uniforms store scene-space directions because scenes and
// importers reason in Godot scene coordinates. Godot spatial light() exposes
// NORMAL/LIGHT in view space, so convert before mixing these values.
vec3 lt_scene_dir_to_view(vec3 scene_dir, mat4 view_matrix) {
	float len = length(scene_dir);
	if (len <= 1e-5) {
		return vec3(0.0, 0.0, 1.0);
	}
	return normalize((view_matrix * vec4(scene_dir / len, 0.0)).xyz);
}


// lilToon's outline-lit tint uses a 2D view-space NdotL. Godot's cull-front
// outline next_pass needs this Y convention to match Unity's outline pass.
vec2 lt_outline_lit_normal_2d_view(vec3 outline_normal_view) {
	return vec2(outline_normal_view.x, -outline_normal_view.y);
}
