extends RefCounted
## Procedural high-frequency rock fracture ShaderMaterial for PRIM_world (`"shader": "rock_fracture"` in PRIM_world.materials).
## Combines UV1 high-to-low baked analytical SDF maps (albedo, tangent-space normal, and packed R=AO / G=Roughness / B=Curvature)
## with seam-free world-space procedural micro-cleavage facets and directional hackle ridges.

static var _cached_shader: Shader


const SHADER_CODE := """
shader_type spatial;
render_mode blend_mix, depth_draw_opaque, cull_back, diffuse_burley, specular_schlick_ggx;

uniform sampler2D tex_albedo : source_color, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D tex_normal : hint_normal, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D tex_orm : hint_default_white, filter_linear_mipmap_anisotropic, repeat_enable;

uniform vec4 albedo_tint : source_color = vec4(1.0, 1.0, 1.0, 1.0);
uniform float macro_normal_scale : hint_range(0.0, 2.5) = 1.0;
uniform float micro_normal_strength : hint_range(0.0, 1.5) = 0.42;
uniform float micro_scale : hint_range(2.0, 60.0) = 18.0;
uniform float ao_strength : hint_range(0.0, 1.0) = 0.92;
uniform float ao_light_affect : hint_range(0.0, 1.0) = 0.82;
uniform float edge_sheen : hint_range(0.0, 0.5) = 0.16;
uniform int debug_view = 0; // 0=Full Hybrid, 1=Macro Bake Only, 2=Raw Low-Poly Clay, 3=AO+Curvature, 4=World Normals

varying vec3 v_world_pos;
varying vec3 v_world_nrm;

// Fast deterministic 3D value-hash and analytical-gradient noise (zero texture fetches, VR-friendly)
vec4 hash43(vec3 p) {
	vec4 p4 = fract(vec4(p.xyzx) * vec4(0.1031, 0.1030, 0.0973, 0.1099));
	p4 += dot(p4, p4.wzxy + 33.33);
	return fract((p4.xxyz + p4.yzzw) * p4.zywx);
}

float hash13(vec3 p) {
	p = fract(p * 0.1031);
	p += dot(p, p.zyx + 31.32);
	return fract((p.x + p.y) * p.z);
}

// Returns vec4(value, d/dx, d/dy, d/dz) for 3D smooth value noise
vec4 noised3(vec3 x) {
	vec3 i = floor(x);
	vec3 w = fract(x);
	vec3 u = w * w * w * (w * (w * 6.0 - 15.0) + 10.0);
	vec3 du = 30.0 * w * w * (w * (w - 2.0) + 1.0);

	float a = hash13(i + vec3(0.0, 0.0, 0.0));
	float b = hash13(i + vec3(1.0, 0.0, 0.0));
	float c = hash13(i + vec3(0.0, 1.0, 0.0));
	float d = hash13(i + vec3(1.0, 1.0, 0.0));
	float e = hash13(i + vec3(0.0, 0.0, 1.0));
	float f = hash13(i + vec3(1.0, 0.0, 1.0));
	float g = hash13(i + vec3(0.0, 1.0, 1.0));
	float h = hash13(i + vec3(1.0, 1.0, 1.0));

	float k0 = a;
	float k1 = b - a;
	float k2 = c - a;
	float k3 = e - a;
	float k4 = a - b - c + d;
	float k5 = a - c - e + g;
	float k6 = a - b - e + f;
	float k7 = -a + b + c - d + e - f - g + h;

	float val = k0 + k1 * u.x + k2 * u.y + k3 * u.z + k4 * u.x * u.y + k5 * u.y * u.z + k6 * u.z * u.x + k7 * u.x * u.y * u.z;
	vec3 drv = du * vec3(
		k1 + k4 * u.y + k6 * u.z + k7 * u.y * u.z,
		k2 + k5 * u.z + k4 * u.x + k7 * u.z * u.x,
		k3 + k6 * u.x + k5 * u.y + k7 * u.x * u.y
	);
	return vec4(val, drv);
}

// Analytical world-space micro-fractography: multi-octave rotated ridged fracture facets & mineral grain (zero periodic corduroy stripes!)
void eval_micro_fracture(vec3 wp, vec3 wn, float curv, out vec3 grad_w, out float glint, out float micro_step) {
	float px_size = length(fwidth(wp));
	float fade_lo = 1.0 - smoothstep(0.012, 0.045, px_size);
	float fade_md = 1.0 - smoothstep(0.005, 0.020, px_size);
	float fade_hi = 1.0 - smoothstep(0.002, 0.008, px_size);

	// Rotated orthonormal frames so octaves never align with world axes or form parallel stripes
	const mat3 R1 = mat3(
		vec3( 0.80,  0.36, -0.48),
		vec3(-0.48,  0.86, -0.17),
		vec3( 0.36,  0.36,  0.86)
	);
	const mat3 R2 = mat3(
		vec3( 0.52, -0.44,  0.73),
		vec3( 0.68,  0.71, -0.18),
		vec3(-0.52,  0.55,  0.66)
	);

	// Octave 1 (~11 cm meso-micro fracture facets, domain-warped)
	vec3 q1 = (R1 * wp) * (micro_scale * 0.48) * vec3(1.0, 1.65, 1.0);
	vec4 n1 = noised3(q1);
	float c1 = n1.x * 2.0 - 1.0;
	// Soft-ridged facet derivative (crisp ridges without periodic waves)
	float s1 = c1 / sqrt(c1 * c1 + 0.06);
	vec3 g1 = (transpose(R1) * (n1.yzw * vec3(1.0, 1.65, 1.0))) * (-s1 * micro_scale * 0.48 * 0.0042 * fade_lo);

	// Octave 2 (~3.5 cm irregular cleavage flakes, warped by n1)
	vec3 q2 = (R2 * wp) * (micro_scale * 1.45) * vec3(1.35, 0.85, 1.15) + 0.85 * n1.xyz;
	vec4 n2 = noised3(q2);
	float c2 = n2.x * 2.0 - 1.0;
	float s2 = c2 / sqrt(c2 * c2 + 0.05);
	float edge_gate = mix(0.65, 1.30, clamp((curv - 0.44) * 2.2, 0.0, 1.0));
	vec3 g2 = (transpose(R2) * (n2.yzw * vec3(1.35, 0.85, 1.15))) * (-s2 * micro_scale * 1.45 * 0.0022 * edge_gate * fade_md);

	// Octave 3 (~1.0 cm fine stone grain & hackle grit at close VR inspection)
	vec3 q3 = wp * (micro_scale * 4.6) + 0.6 * n2.xyz;
	vec4 n3 = noised3(q3);
	vec3 g3 = n3.yzw * (micro_scale * 4.6 * 0.00075 * fade_hi);

	micro_step = (0.5 - abs(c1)) * fade_lo + 0.4 * (0.5 - abs(c2)) * fade_md;
	glint = smoothstep(0.68, 0.92, n2.x * 0.65 + n3.x * 0.35) * fade_md;

	grad_w = g1 + g2 + g3;
	grad_w -= wn * dot(grad_w, wn);
}

void vertex() {
	v_world_pos = (MODEL_MATRIX * vec4(VERTEX, 1.0)).xyz;
	v_world_nrm = normalize(MODEL_NORMAL_MATRIX * NORMAL);
}

void fragment() {
	vec3 alb = texture(tex_albedo, UV).rgb * albedo_tint.rgb;
	vec3 orm = texture(tex_orm, UV).rgb;
	float ao = mix(1.0, orm.r, ao_strength);
	float rough_base = orm.g;
	float curv = orm.b; // 0.5 = flat, >0.5 = convex arête, <0.5 = concave fissure

	vec3 n_ts = texture(tex_normal, UV).rgb * 2.0 - 1.0;
	n_ts.xy *= macro_normal_scale;

	vec3 grad_w = vec3(0.0);
	float glint = 0.0;
	float m_step = 0.0;
	if (debug_view == 0 && micro_normal_strength > 0.001) {
		eval_micro_fracture(v_world_pos, normalize(v_world_nrm), curv, grad_w, glint, m_step);
		// Transform world-space surface gradient into View Space and project onto (TANGENT, BINORMAL):
		// mathematically invariant across UV chart rotations, so zero xatlas seam breaks!
		vec3 grad_view = (VIEW_MATRIX * vec4(grad_w, 0.0)).xyz;
		n_ts.x -= dot(grad_view, TANGENT) * micro_normal_strength;
		n_ts.y -= dot(grad_view, BINORMAL) * micro_normal_strength;
	}
	n_ts = normalize(n_ts);

	float edge_hi = clamp((curv - 0.53) * 2.4, 0.0, 1.0);
	float cleft_lo = clamp((0.46 - curv) * 2.4, 0.0, 1.0);

	if (debug_view == 2) {
		// Raw low-poly clay (flat normal map, neutral studio albedo, no baked AO)
		ALBEDO = vec3(0.11, 0.105, 0.10);
		ROUGHNESS = 0.72;
		SPECULAR = 0.45;
		AO = 1.0;
	} else if (debug_view == 3) {
		// Visualize baked Volumetric AO (R) and Implicit Curvature (B)
		ALBEDO = vec3(orm.r, orm.r * 0.7 + curv * 0.3, curv);
		ROUGHNESS = 0.85;
		SPECULAR = 0.2;
		AO = 1.0;
	} else if (debug_view == 4) {
		vec3 n_view = normalize(TANGENT * n_ts.x + BINORMAL * n_ts.y + NORMAL * n_ts.z);
		vec3 n_world = normalize((INV_VIEW_MATRIX * vec4(n_view, 0.0)).xyz);
		ALBEDO = n_world * 0.5 + 0.5;
		ROUGHNESS = 0.9;
		SPECULAR = 0.1;
		AO = 1.0;
	} else {
		// Mode 0 (Full Hybrid) or Mode 1 (Macro Bake Only)
		float step_tint = (debug_view == 0) ? (1.0 + 0.09 * m_step + 0.05 * glint) : 1.0;
		ALBEDO = alb * step_tint;
		ROUGHNESS = clamp(rough_base - edge_sheen * 0.55 * edge_hi - ((debug_view == 0) ? 0.08 * glint : 0.0) + 0.08 * cleft_lo, 0.54, 0.97);
		SPECULAR = clamp(0.32 + 0.14 * edge_hi, 0.18, 0.55);
		METALLIC = 0.0;
		AO = ao;
		AO_LIGHT_AFFECT = ao_light_affect;
		NORMAL_MAP = n_ts * 0.5 + 0.5;
		NORMAL_MAP_DEPTH = 1.0;
	}
}
"""


static func get_shader() -> Shader:
	if _cached_shader == null:
		_cached_shader = Shader.new()
		_cached_shader.code = SHADER_CODE
	return _cached_shader


static func from_standard_material(std: BaseMaterial3D, cfg: Dictionary, mipped_cb: Callable) -> ShaderMaterial:
	var sm := ShaderMaterial.new()
	sm.resource_name = std.resource_name
	sm.shader = get_shader()

	var t_alb := mipped_cb.call(std.albedo_texture, false) as Texture2D
	var t_nrm := mipped_cb.call(std.normal_texture, true) as Texture2D
	# GLTFDocument imports metallicRoughnessTexture or occlusionTexture onto orm/roughness/ao slots
	var raw_orm: Texture2D = std.ao_texture if std.ao_texture != null else std.roughness_texture
	var t_orm := mipped_cb.call(raw_orm, false) as Texture2D

	if t_alb != null:
		sm.set_shader_parameter("tex_albedo", t_alb)
	if t_nrm != null:
		sm.set_shader_parameter("tex_normal", t_nrm)
	if t_orm != null:
		sm.set_shader_parameter("tex_orm", t_orm)

	sm.set_shader_parameter("albedo_tint", std.albedo_color)
	sm.set_shader_parameter("macro_normal_scale", float(cfg.get("macro_normal_scale", std.normal_scale if std.normal_enabled else 1.0)))
	sm.set_shader_parameter("micro_normal_strength", float(cfg.get("micro_normal_strength", 0.42)))
	sm.set_shader_parameter("micro_scale", float(cfg.get("micro_scale", 18.0)))
	sm.set_shader_parameter("ao_strength", float(cfg.get("ao_strength", 0.92)))
	sm.set_shader_parameter("ao_light_affect", float(cfg.get("ao_light_affect", 0.82)))
	sm.set_shader_parameter("edge_sheen", float(cfg.get("edge_sheen", 0.16)))
	return sm
