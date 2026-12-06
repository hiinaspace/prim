extends RefCounted
## Procedural high-frequency rock fracture ShaderMaterial for PRIM_world (`"shader": "rock_fracture"` in PRIM_world.materials).
## Supports both tangent-space (`normal_space: "tangent"`, default) and seam-free object-space (`normal_space: "object"`)
## UV1 high-to-low baked SDF normal maps, layered with infinite-resolution world-space 3D Voronoi micro-cleavage facets
## and dry matte mineral roughness (eliminating close-up bilinear stairstepping and UV-seam ridge zippers).

static var _cached_shader: Shader


const SHADER_CODE := """
shader_type spatial;
render_mode blend_mix, depth_draw_opaque, cull_back, diffuse_burley, specular_schlick_ggx;

uniform sampler2D tex_albedo : source_color, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D tex_normal : hint_normal, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D tex_orm : hint_default_white, filter_linear_mipmap_anisotropic, repeat_enable;

uniform vec4 albedo_tint : source_color = vec4(1.0, 1.0, 1.0, 1.0);
uniform bool use_object_space_normal = false;
uniform float macro_normal_scale : hint_range(0.0, 2.5) = 1.0;
uniform float micro_normal_strength : hint_range(0.0, 1.5) = 0.42;
uniform float micro_scale : hint_range(2.0, 60.0) = 18.0;
uniform float ao_strength : hint_range(0.0, 1.0) = 0.92;
uniform float ao_light_affect : hint_range(0.0, 1.0) = 0.82;
uniform float edge_sheen : hint_range(0.0, 0.5) = 0.12;
uniform int debug_view = 0; // 0=Full Hybrid, 1=Macro Bake Only, 2=Raw Low-Poly Clay, 3=AO+Curvature, 4=World Normals

varying vec3 v_world_pos;
varying vec3 v_world_nrm;

vec3 hash33(vec3 p3) {
	p3 = fract(p3 * vec3(0.1031, 0.1030, 0.0973));
	p3 += dot(p3, p3.yxz + 33.33);
	return fract((p3.xxy + p3.yxx) * p3.zyx);
}

float hash13(vec3 p) {
	p = fract(p * 0.1031);
	p += dot(p, p.zyx + 31.32);
	return fract((p.x + p.y) * p.z);
}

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

// 3D Voronoi cellular micro-cleavage: returns per-cell planar tilt vector (flat fractured rock facets, not wavy blobs!)
// and distance to nearest cell border (micro-fracture seam darkening).
void voronoi_cleavage(vec3 x, out vec3 cell_tilt, out float border_dist, out float cell_id) {
	vec3 n = floor(x);
	vec3 f = fract(x);
	float d1 = 8.0;
	float d2 = 8.0;
	vec3 best_id = vec3(0.0);
	for (int k = -1; k <= 1; k++) {
		for (int j = -1; j <= 1; j++) {
			for (int i = -1; i <= 1; i++) {
				vec3 g = vec3(float(i), float(j), float(k));
				vec3 o = hash33(n + g);
				vec3 r = g + (0.15 + 0.70 * o) - f;
				float d = dot(r, r);
				if (d < d1) {
					d2 = d1;
					d1 = d;
					best_id = n + g;
				} else if (d < d2) {
					d2 = d;
				}
			}
		}
	}
	vec3 h = hash33(best_id + vec3(19.1, 7.3, 41.7));
	cell_tilt = normalize(h * 2.0 - 1.0);
	border_dist = sqrt(d2) - sqrt(d1);
	cell_id = h.x;
}

// Infinite-resolution world-space micro-fractography: piecewise-planar Voronoi cleavage facets + fine dry mineral grain
// (zero bilinear stairstepping at 15 cm in VR, zero wavy/crumpled-leather sheen).
void eval_micro_fracture(vec3 wp, vec3 wn, float curv, out vec3 delta_n_w, out float glint, out float seam_ao, out float grain_tint) {
	float px_size = length(fwidth(wp));
	float fade_med = 1.0 - smoothstep(0.008, 0.032, px_size);
	float fade_hi  = 1.0 - smoothstep(0.002, 0.009, px_size);

	const mat3 R1 = mat3(
		vec3( 0.80,  0.36, -0.48),
		vec3(-0.48,  0.86, -0.17),
		vec3( 0.36,  0.36,  0.86)
	);

	// 1. Medium planar cleavage facets (~5..7 cm fractured rock chips, stretched slightly along bedding)
	vec3 tilt1;
	float b1, id1;
	vec3 p1 = (R1 * wp) * (micro_scale * 0.75) * vec3(0.85, 1.45, 0.85);
	voronoi_cleavage(p1, tilt1, b1, id1);
	float chip_seam = 1.0 - smoothstep(0.0, 0.09, b1);

	// 2. Fine crystalline cleavage facets (~1.6 cm interlocking mineral planes)
	vec3 tilt2;
	float b2, id2;
	vec3 p2 = wp * (micro_scale * 2.4);
	voronoi_cleavage(p2, tilt2, b2, id2);

	// 3. Dry micro-mineral grit (~4 mm high-frequency matte stone tooth)
	vec4 n3 = noised3(wp * (micro_scale * 6.5));
	float edge_gate = mix(0.70, 1.25, clamp((curv - 0.45) * 2.2, 0.0, 1.0));

	delta_n_w = tilt1 * (0.20 * fade_med) + tilt2 * (0.14 * edge_gate * fade_hi) + n3.yzw * (0.045 * fade_hi);
	// Keep perturbation tangent to the macro rock face so planar faces get crisp micro-facet tilts without warping silhouette
	delta_n_w -= wn * dot(delta_n_w, wn);

	seam_ao = 1.0 - 0.22 * chip_seam * fade_med;
	grain_tint = 1.0 + (id1 - 0.5) * 0.14 * fade_med + (id2 - 0.5) * 0.10 * fade_hi + (n3.x - 0.5) * 0.08 * fade_hi;
	glint = smoothstep(0.76, 0.96, id2) * fade_hi;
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

	vec3 wn_geo = normalize(v_world_nrm);
	vec3 delta_n_w = vec3(0.0);
	float glint = 0.0;
	float seam_ao = 1.0;
	float grain_tint = 1.0;

	if (debug_view == 2) {
		ALBEDO = vec3(0.11, 0.105, 0.10);
		ROUGHNESS = 0.84;
		SPECULAR = 0.30;
		AO = 1.0;
	} else if (debug_view == 3) {
		ALBEDO = vec3(orm.r, orm.r * 0.7 + curv * 0.3, curv);
		ROUGHNESS = 0.88;
		SPECULAR = 0.15;
		AO = 1.0;
	} else if (use_object_space_normal) {
		// Seam-free Object/World-Space Normal Map path: immune to xatlas UV chart rotations and tangent splits!
		vec3 n_obj = normalize(texture(tex_normal, UV).rgb * 2.0 - 1.0);
		// Transform object-space normal to world space (static world node: MODEL_NORMAL_MATRIX is identity/rigid)
		vec3 n_w = normalize(MODEL_NORMAL_MATRIX * n_obj);
		// Blend strength relative to smooth geometric normal if macro_normal_scale != 1
		n_w = normalize(mix(wn_geo, n_w, clamp(macro_normal_scale, 0.0, 1.5)));
		if (debug_view == 0 && micro_normal_strength > 0.001) {
			eval_micro_fracture(v_world_pos, n_w, curv, delta_n_w, glint, seam_ao, grain_tint);
			n_w = normalize(n_w + delta_n_w * micro_normal_strength);
		}
		if (debug_view == 4) {
			ALBEDO = n_w * 0.5 + 0.5;
			ROUGHNESS = 0.9;
			SPECULAR = 0.1;
			AO = 1.0;
		} else {
			float edge_hi = clamp((curv - 0.53) * 2.4, 0.0, 1.0);
			float cleft_lo = clamp((0.46 - curv) * 2.4, 0.0, 1.0);
			ALBEDO = alb * ((debug_view == 0) ? grain_tint : 1.0);
			ROUGHNESS = clamp(rough_base - edge_sheen * 0.45 * edge_hi - ((debug_view == 0) ? 0.14 * glint : 0.0) + 0.08 * cleft_lo, 0.62, 0.98);
			SPECULAR = clamp(0.24 + 0.12 * edge_hi + 0.10 * glint, 0.14, 0.46);
			METALLIC = 0.0;
			AO = ao * ((debug_view == 0) ? seam_ao : 1.0);
			AO_LIGHT_AFFECT = ao_light_affect;
			NORMAL = normalize((VIEW_MATRIX * vec4(n_w, 0.0)).xyz);
		}
	} else {
		// Backwards-compatible Tangent-Space Normal Map path
		vec3 n_ts = texture(tex_normal, UV).rgb * 2.0 - 1.0;
		n_ts.xy *= macro_normal_scale;
		if (debug_view == 0 && micro_normal_strength > 0.001) {
			eval_micro_fracture(v_world_pos, wn_geo, curv, delta_n_w, glint, seam_ao, grain_tint);
			vec3 dn_view = (VIEW_MATRIX * vec4(delta_n_w, 0.0)).xyz;
			n_ts.x += dot(dn_view, TANGENT) * micro_normal_strength;
			n_ts.y += dot(dn_view, BINORMAL) * micro_normal_strength;
		}
		n_ts = normalize(n_ts);
		if (debug_view == 4) {
			vec3 n_view = normalize(TANGENT * n_ts.x + BINORMAL * n_ts.y + NORMAL * n_ts.z);
			vec3 n_world = normalize((INV_VIEW_MATRIX * vec4(n_view, 0.0)).xyz);
			ALBEDO = n_world * 0.5 + 0.5;
			ROUGHNESS = 0.9;
			SPECULAR = 0.1;
			AO = 1.0;
		} else {
			float edge_hi = clamp((curv - 0.53) * 2.4, 0.0, 1.0);
			float cleft_lo = clamp((0.46 - curv) * 2.4, 0.0, 1.0);
			ALBEDO = alb * ((debug_view == 0) ? grain_tint : 1.0);
			ROUGHNESS = clamp(rough_base - edge_sheen * 0.45 * edge_hi - ((debug_view == 0) ? 0.14 * glint : 0.0) + 0.08 * cleft_lo, 0.62, 0.98);
			SPECULAR = clamp(0.24 + 0.12 * edge_hi + 0.10 * glint, 0.14, 0.46);
			METALLIC = 0.0;
			AO = ao * ((debug_view == 0) ? seam_ao : 1.0);
			AO_LIGHT_AFFECT = ao_light_affect;
			NORMAL_MAP = n_ts * 0.5 + 0.5;
			NORMAL_MAP_DEPTH = 1.0;
		}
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

	var is_obj_space := str(cfg.get("normal_space", "tangent")) == "object"
	var t_alb := mipped_cb.call(std.albedo_texture, false) as Texture2D
	# Note: for object-space normals, generate ordinary linear RGB mipmaps (not tangent-space normal_map renormalization!)
	var t_nrm := mipped_cb.call(std.normal_texture, not is_obj_space) as Texture2D
	var raw_orm: Texture2D = std.ao_texture if std.ao_texture != null else std.roughness_texture
	var t_orm := mipped_cb.call(raw_orm, false) as Texture2D

	if t_alb != null:
		sm.set_shader_parameter("tex_albedo", t_alb)
	if t_nrm != null:
		sm.set_shader_parameter("tex_normal", t_nrm)
	if t_orm != null:
		sm.set_shader_parameter("tex_orm", t_orm)

	sm.set_shader_parameter("albedo_tint", std.albedo_color)
	sm.set_shader_parameter("use_object_space_normal", is_obj_space)
	sm.set_shader_parameter("macro_normal_scale", float(cfg.get("macro_normal_scale", std.normal_scale if std.normal_enabled else 1.0)))
	sm.set_shader_parameter("micro_normal_strength", float(cfg.get("micro_normal_strength", 0.42)))
	sm.set_shader_parameter("micro_scale", float(cfg.get("micro_scale", 18.0)))
	sm.set_shader_parameter("ao_strength", float(cfg.get("ao_strength", 0.92)))
	sm.set_shader_parameter("ao_light_affect", float(cfg.get("ao_light_affect", 0.82)))
	sm.set_shader_parameter("edge_sheen", float(cfg.get("edge_sheen", 0.12)))
	return sm
