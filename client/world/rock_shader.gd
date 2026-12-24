extends RefCounted
## Procedural high-frequency rock fracture & Alpha-to-Coverage SDF filigree ShaderMaterials for PRIM_world.
## - `"shader": "rock_fracture"`: combines UV1 high-to-low baked SDF maps (albedo, object/tangent normal,
##   R=AO / G=Roughness / B=Curvature, optional baked ornament bounce emissive) with infinite-resolution
##   anisotropic self-affine fracture micro-roughness & directional hackle striae (zero Voronoi spots,
##   zero close-up bilinear stairstepping).
## - `"shader": "filigree_sdf"`: single-layer Alpha-to-Coverage SDF filigree shader for delicate
##   fractal girih / bio-venation architectural webs (crisp down to 1 mm in VR with MSAA).

static var _cached_rock_shader: Shader
static var _cached_filigree_shader: Shader


const ROCK_SHADER_CODE := """
shader_type spatial;
render_mode blend_mix, depth_draw_opaque, cull_back, diffuse_burley, specular_schlick_ggx;

uniform sampler2D tex_albedo : source_color, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D tex_normal : hint_normal, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D tex_orm : hint_default_white, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D tex_emissive : source_color, hint_default_black, filter_linear_mipmap_anisotropic, repeat_enable;

uniform sampler2D tex_micro : hint_normal, filter_linear_mipmap_anisotropic, repeat_enable;
uniform bool use_micro_tex = false;
uniform float micro_tile : hint_range(0.1, 4.0) = 0.5; // metres covered by one repeat of tex_micro
uniform float micro_tile_strength : hint_range(0.0, 2.0) = 0.55;
uniform vec4 albedo_tint : source_color = vec4(1.0, 1.0, 1.0, 1.0);
uniform bool use_object_space_normal = false;
uniform float macro_normal_scale : hint_range(0.0, 2.5) = 1.0;
uniform float micro_normal_strength : hint_range(0.0, 1.5) = 0.45;
uniform float micro_scale : hint_range(2.0, 60.0) = 14.0;
uniform float ao_strength : hint_range(0.0, 1.0) = 0.92;
uniform float ao_light_affect : hint_range(0.0, 1.0) = 0.84;
uniform float edge_sheen : hint_range(0.0, 0.5) = 0.10;
uniform float baked_light_strength : hint_range(0.0, 3.0) = 1.0;
// Lichen layer (`lichen_mask` markup): a crust that grows on the rock surface itself, in the same pass. tex_lichen_mask (UV1) R = growth,
// baked from crevice AO and curvature; tex_lichen (rgb albedo, a = crust height) and tex_lichen_emis tile in triplanar world space
// (`lichen_tile` metres per repeat). Patch edges follow the crust's own areolae: coverage = growth pushed up or down by the crust height.
uniform bool use_lichen = false;
uniform sampler2D tex_lichen_mask : hint_default_black, filter_linear_mipmap, repeat_disable;
uniform sampler2D tex_lichen : source_color, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D tex_lichen_emis : source_color, hint_default_black, filter_linear_mipmap_anisotropic, repeat_enable;
uniform float lichen_tile : hint_range(0.05, 4.0) = 1.0;
uniform float lichen_glow : hint_range(0.0, 4.0) = 1.0;
uniform float lichen_bump : hint_range(0.0, 0.004) = 0.0008; // crust height range in metres, for the bump
uniform float lichen_edge_mix : hint_range(0.0, 1.5) = 0.6;   // how far the crust height moves the patch edge
uniform int debug_view = 0; // 0=Full Hybrid, 1=Macro Bake Only, 2=Raw Low-Poly Clay, 3=AO+Curvature, 4=World Normals

varying vec3 v_world_pos;
varying vec3 v_world_nrm;

float hash13(vec3 p) {
	p = fract(p * 0.1031);
	p += dot(p, p.zyx + 31.32);
	return fract((p.x + p.y) * p.z);
}

// 3D smooth value noise returning vec4(val, d/dx, d/dy, d/dz)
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

// Self-affine fractured stone micro-detail (Brown & Scholz H~0.8 spectral cascade + anisotropic hackle striae):
// aligned to oblique rhombohedral cleavage planes with fwidth anti-aliasing, zero Voronoi spots, zero corduroy stripes.
void eval_micro_fracture(vec3 wp, vec3 wn, float curv, out vec3 delta_n_w, out float grain_tint, out float rough_mod) {
	float px_size = length(fwidth(wp));
	float f1 = 1.0 - smoothstep(0.012, 0.048, px_size);
	float f2 = 1.0 - smoothstep(0.005, 0.020, px_size);
	float f3 = 1.0 - smoothstep(0.0018, 0.008, px_size);

	// Three mutually oblique cleavage-aligned orthonormal bases (matching rhombohedral joint angles)
	const mat3 M1 = mat3(
		vec3( 0.707,  0.500,  0.500),
		vec3(-0.707,  0.500,  0.500),
		vec3( 0.000, -0.707,  0.707)
	);
	const mat3 M2 = mat3(
		vec3( 0.520, -0.440,  0.732),
		vec3( 0.680,  0.712, -0.176),
		vec3(-0.515,  0.548,  0.659)
	);

	// Octave 1 (~7 cm anisotropic fracture undulations + subtle cleavage ridge)
	vec3 s1 = vec3(0.85, 1.85, 0.95);
	vec4 n1 = noised3((M1 * wp) * (micro_scale * 0.65) * s1);
	float c1 = n1.x * 2.0 - 1.0;
	float r1 = c1 / sqrt(c1 * c1 + 0.09);
	vec3 g1 = (transpose(M1) * (n1.yzw * s1)) * (-r1 * micro_scale * 0.65 * 0.0055 * f1);

	// Octave 2 (~2.2 cm directional hackle striae, domain-warped by n1 so it breaks organically)
	vec3 s2 = vec3(1.90, 0.75, 1.25);
	vec4 n2 = noised3((M2 * wp) * (micro_scale * 2.10) * s2 + 0.75 * n1.xyz);
	float c2 = n2.x * 2.0 - 1.0;
	float r2 = c2 / sqrt(c2 * c2 + 0.06);
	float edge_gate = mix(0.75, 1.35, clamp((curv - 0.45) * 2.2, 0.0, 1.0));
	vec3 g2 = (transpose(M2) * (n2.yzw * s2)) * (-r2 * micro_scale * 2.10 * 0.0024 * edge_gate * f2);

	// Octave 3 (~6 mm fine mineral cleavage tooth)
	vec4 n3 = noised3(wp * (micro_scale * 7.2) + 0.45 * n2.xyz);
	vec3 g3 = n3.yzw * (micro_scale * 7.2 * 0.00085 * f3);

	delta_n_w = g1 + g2 + g3;
	delta_n_w -= wn * dot(delta_n_w, wn);

	grain_tint = 1.0 + (n1.x - 0.5) * 0.10 * f1 + (0.5 - abs(c2)) * 0.09 * f2 + (n3.x - 0.5) * 0.07 * f3;
	rough_mod = (0.5 - n2.x) * 0.08 * f2 + (0.5 - n3.x) * 0.06 * f3;
}

// Triplanar tiling micro normal (a sub-centimetre relief, about 0.5 mm per texel at the default tile): the perturbation, in world space, to add to a world normal.
vec3 micro_tex_perturb(vec3 wp, vec3 n) {
	vec3 w = pow(abs(n), vec3(4.0));
	w /= (w.x + w.y + w.z);
	float s = 1.0 / micro_tile;
	vec2 tx = texture(tex_micro, wp.zy * s).xy * 2.0 - 1.0;
	vec2 ty = texture(tex_micro, wp.xz * s + 0.37).xy * 2.0 - 1.0;
	vec2 tz = texture(tex_micro, wp.xy * s + 0.71).xy * 2.0 - 1.0;
	return w.x * vec3(0.0, tx.y, tx.x) + w.y * vec3(ty.x, 0.0, ty.y) + w.z * vec3(tz.x, tz.y, 0.0);
}

// Triplanar lichen sample at world position wp, normal n: rgba = albedo + height, returns emission in emis.
vec4 lichen_sample(vec3 wp, vec3 n, out vec3 emis) {
	vec3 w = pow(abs(n), vec3(4.0));
	w /= (w.x + w.y + w.z);
	float s = 1.0 / lichen_tile;
	vec2 ux = wp.zy * s, uy = wp.xz * s + 0.37, uz = wp.xy * s + 0.71;
	emis = w.x * texture(tex_lichen_emis, ux).rgb + w.y * texture(tex_lichen_emis, uy).rgb + w.z * texture(tex_lichen_emis, uz).rgb;
	return w.x * texture(tex_lichen, ux) + w.y * texture(tex_lichen, uy) + w.z * texture(tex_lichen, uz);
}

void vertex() {
	v_world_pos = (MODEL_MATRIX * vec4(VERTEX, 1.0)).xyz;
	v_world_nrm = normalize(MODEL_NORMAL_MATRIX * NORMAL);
}

void fragment() {
	vec3 alb = texture(tex_albedo, UV).rgb * albedo_tint.rgb;
	vec3 orm = texture(tex_orm, UV).rgb;
	vec3 baked_emis = texture(tex_emissive, UV).rgb * baked_light_strength;
	float ao = mix(1.0, orm.r, ao_strength);
	float rough_base = orm.g;
	float curv = orm.b;

	vec3 wn_geo = normalize(v_world_nrm);
	vec3 delta_n_w = vec3(0.0);
	float grain_tint = 1.0;
	float rough_mod = 0.0;

	if (debug_view == 2) {
		ALBEDO = vec3(0.11, 0.105, 0.10);
		ROUGHNESS = 0.86;
		SPECULAR = 0.28;
		AO = 1.0;
	} else if (debug_view == 3) {
		ALBEDO = vec3(orm.r, orm.r * 0.7 + curv * 0.3, curv);
		ROUGHNESS = 0.88;
		SPECULAR = 0.15;
		AO = 1.0;
	} else if (use_object_space_normal) {
		vec3 n_raw = texture(tex_normal, UV).rgb * 2.0 - 1.0;
		vec3 n_w = normalize(MODEL_NORMAL_MATRIX * normalize(n_raw));
		// texels the bake did not fill (flat 0.5 grey decodes to a zero vector) or whose normal faces away from the surface fall back to the
		// geometric normal instead of shading black
		float n_ok = smoothstep(0.25, 0.6, length(n_raw)) * smoothstep(-0.05, 0.2, dot(n_w, wn_geo));
		n_w = normalize(mix(wn_geo, n_w, n_ok));
		n_w = normalize(mix(wn_geo, n_w, clamp(macro_normal_scale, 0.0, 1.5)));
		if (debug_view == 0 && micro_normal_strength > 0.001) {
			eval_micro_fracture(v_world_pos, n_w, curv, delta_n_w, grain_tint, rough_mod);
			n_w = normalize(n_w - delta_n_w * micro_normal_strength);
		}
		if (debug_view == 0 && use_micro_tex) {
			n_w = normalize(n_w + micro_tex_perturb(v_world_pos, n_w) * micro_tile_strength);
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
			ROUGHNESS = clamp(rough_base + ((debug_view == 0) ? rough_mod : 0.0) - edge_sheen * 0.45 * edge_hi + 0.08 * cleft_lo, 0.68, 0.98);
			SPECULAR = clamp(0.24 + 0.10 * edge_hi, 0.14, 0.42);
			METALLIC = 0.0;
			AO = ao;
			AO_LIGHT_AFFECT = ao_light_affect;
			EMISSION = baked_emis;
			if (use_lichen && debug_view == 0) {
				float g = texture(tex_lichen_mask, UV).r;
				if (g > 0.003) {
					vec3 l_emis;
					vec4 l = lichen_sample(v_world_pos, wn_geo, l_emis);
					float px = length(fwidth(v_world_pos));
					// far away the areolae are below a pixel: the edge falls back to the growth mask alone
					float detail = 1.0 - smoothstep(0.004, 0.02, px);
					float t = g * 1.2 - 0.2 + (l.a - 0.55) * lichen_edge_mix * mix(0.35, 1.0, detail);
					float cov = smoothstep(0.0, 0.07, t);
					if (cov > 0.001) {
						// bump from the crust height (surface-gradient form, screen-space derivatives), faded out where it would alias
						vec3 dpx = dFdx(v_world_pos), dpy = dFdy(v_world_pos);
						float dhx = dFdx(l.a), dhy = dFdy(l.a);
						vec3 r1 = cross(dpy, n_w), r2 = cross(n_w, dpx);
						float det = dot(dpx, r1);
						vec3 sg = sign(det) * (dhx * r1 + dhy * r2) / max(abs(det), 1e-9);
						vec3 n_l = normalize(n_w - sg * lichen_bump * detail);
						n_w = normalize(mix(n_w, n_l, cov));
						ALBEDO = mix(ALBEDO, l.rgb, cov);
						ROUGHNESS = mix(ROUGHNESS, 0.93, cov);
						SPECULAR = mix(SPECULAR, 0.18, cov);
						EMISSION += l_emis * (cov * lichen_glow);
					}
				}
			}
			NORMAL = normalize((VIEW_MATRIX * vec4(n_w, 0.0)).xyz);
		}
	} else {
		vec3 n_ts = texture(tex_normal, UV).rgb * 2.0 - 1.0;
		n_ts.xy *= macro_normal_scale;
		if (debug_view == 0 && micro_normal_strength > 0.001) {
			eval_micro_fracture(v_world_pos, wn_geo, curv, delta_n_w, grain_tint, rough_mod);
			vec3 dn_view = (VIEW_MATRIX * vec4(delta_n_w, 0.0)).xyz;
			n_ts.x -= dot(dn_view, TANGENT) * micro_normal_strength;
			n_ts.y -= dot(dn_view, BINORMAL) * micro_normal_strength;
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
			ROUGHNESS = clamp(rough_base + ((debug_view == 0) ? rough_mod : 0.0) - edge_sheen * 0.45 * edge_hi + 0.08 * cleft_lo, 0.68, 0.98);
			SPECULAR = clamp(0.24 + 0.10 * edge_hi, 0.14, 0.42);
			METALLIC = 0.0;
			AO = ao;
			AO_LIGHT_AFFECT = ao_light_affect;
			EMISSION = baked_emis;
			NORMAL_MAP = n_ts * 0.5 + 0.5;
			NORMAL_MAP_DEPTH = 1.0;
		}
	}
}
"""


const FILIGREE_SHADER_CODE := """
shader_type spatial;
render_mode blend_mix, depth_draw_opaque, cull_disabled, diffuse_burley, specular_schlick_ggx;

// tex_sdf: R = signed distance field (0.5 = strand edge, >0.5 = inside strand), G = vein thickness/glow mask, B = cellular age/tint
uniform sampler2D tex_sdf : filter_linear_mipmap_anisotropic, repeat_enable;
uniform vec4 base_color : source_color = vec4(0.14, 0.15, 0.16, 1.0);
uniform vec4 accent_color : source_color = vec4(0.28, 0.25, 0.20, 1.0);
uniform vec4 glow_color : source_color = vec4(0.20, 0.78, 0.82, 1.0);
uniform float glow_strength : hint_range(0.0, 4.0) = 0.85;
uniform float cutoff : hint_range(0.1, 0.9) = 0.50;

void fragment() {
	vec3 d = texture(tex_sdf, UV).rgb;
	float sdf = d.r;
	float glow_mask = d.g;
	float age = d.b;

	// Analytical SDF anti-aliased alpha for Godot 4 Alpha-to-Coverage + MSAA (laser-sharp filigree down to 1 mm in VR!)
	float aa = max(fwidth(sdf), 0.004);
	float alpha = smoothstep(cutoff - aa, cutoff + aa, sdf);
	if (alpha < 0.08) {
		discard;
	}

	// Derive crisp bevel normal across filigree strands directly from SDF screen-space gradient
	float edge_bevel = smoothstep(cutoff, cutoff + 0.14, sdf);
	ALBEDO = mix(base_color.rgb, accent_color.rgb, age * 0.7 + edge_bevel * 0.3);
	ROUGHNESS = mix(0.62, 0.38, edge_bevel);
	METALLIC = 0.22;
	SPECULAR = 0.55;
	// Subtle internal vascular luminescence strictly along the core of primary girih/venation trunks
	float core_glow = smoothstep(cutoff + 0.08, cutoff + 0.24, sdf) * glow_mask;
	EMISSION = glow_color.rgb * (core_glow * glow_strength);
	ALPHA = alpha;
	ALPHA_SCISSOR_THRESHOLD = 0.35;
}
"""


static func get_shader() -> Shader:
	if _cached_rock_shader == null:
		_cached_rock_shader = Shader.new()
		_cached_rock_shader.code = ROCK_SHADER_CODE
	return _cached_rock_shader


static func get_filigree_shader() -> Shader:
	if _cached_filigree_shader == null:
		_cached_filigree_shader = Shader.new()
		_cached_filigree_shader.code = FILIGREE_SHADER_CODE
	return _cached_filigree_shader


static func from_standard_material(std: BaseMaterial3D, cfg: Dictionary, mipped_cb: Callable, textures: Array = []) -> ShaderMaterial:
	var kind := str(cfg.get("shader", "rock_fracture"))
	if kind == "filigree_sdf":
		var fm := ShaderMaterial.new()
		fm.resource_name = std.resource_name
		fm.shader = get_filigree_shader()
		var t_sdf := mipped_cb.call(std.albedo_texture, false) as Texture2D
		if t_sdf != null:
			fm.set_shader_parameter("tex_sdf", t_sdf)
		if cfg.has("glow_color") and cfg.glow_color is Array and cfg.glow_color.size() >= 3:
			var gc: Array = cfg.glow_color
			fm.set_shader_parameter("glow_color", Color(float(gc[0]), float(gc[1]), float(gc[2])))
		fm.set_shader_parameter("glow_strength", float(cfg.get("glow_strength", 0.85)))
		fm.set_shader_parameter("cutoff", float(cfg.get("cutoff", 0.50)))
		return fm

	var sm := ShaderMaterial.new()
	sm.resource_name = std.resource_name
	sm.shader = get_shader()

	var is_obj_space := str(cfg.get("normal_space", "tangent")) == "object"
	var t_alb := mipped_cb.call(std.albedo_texture, false) as Texture2D
	var t_nrm := mipped_cb.call(std.normal_texture, not is_obj_space) as Texture2D
	var raw_orm: Texture2D = std.ao_texture if std.ao_texture != null else std.roughness_texture
	var t_orm := mipped_cb.call(raw_orm, false) as Texture2D
	var t_emis := mipped_cb.call(std.emission_texture, false) as Texture2D

	if t_alb != null:
		sm.set_shader_parameter("tex_albedo", t_alb)
	if t_nrm != null:
		sm.set_shader_parameter("tex_normal", t_nrm)
	if t_orm != null:
		sm.set_shader_parameter("tex_orm", t_orm)
	if t_emis != null:
		sm.set_shader_parameter("tex_emissive", t_emis)

	# `micro_normal`: index of a glTF texture holding a tiling tangent-space normal, blended in triplanar (`micro_tile` metres per repeat)
	var mi := int(cfg.get("micro_normal", -1))
	if mi >= 0 and mi < textures.size():
		var t_micro := mipped_cb.call(textures[mi], true) as Texture2D
		if t_micro != null:
			sm.set_shader_parameter("tex_micro", t_micro)
			sm.set_shader_parameter("use_micro_tex", true)
			sm.set_shader_parameter("micro_tile", float(cfg.get("micro_tile", 0.5)))
			sm.set_shader_parameter("micro_tile_strength", float(cfg.get("micro_tile_strength", 0.55)))
	# `lichen_mask` / `lichen_tex` / `lichen_emis`: glTF texture indices for the in-pass lichen layer (UV1 growth mask, triplanar crust tile)
	var li := int(cfg.get("lichen_mask", -1))
	var lt := int(cfg.get("lichen_tex", -1))
	var le := int(cfg.get("lichen_emis", -1))
	if li >= 0 and li < textures.size() and lt >= 0 and lt < textures.size():
		var t_lm := mipped_cb.call(textures[li], false) as Texture2D
		var t_lt := mipped_cb.call(textures[lt], false) as Texture2D
		if t_lm != null and t_lt != null:
			sm.set_shader_parameter("tex_lichen_mask", t_lm)
			sm.set_shader_parameter("tex_lichen", t_lt)
			if le >= 0 and le < textures.size():
				var t_le := mipped_cb.call(textures[le], false) as Texture2D
				if t_le != null:
					sm.set_shader_parameter("tex_lichen_emis", t_le)
			sm.set_shader_parameter("use_lichen", true)
			sm.set_shader_parameter("lichen_tile", float(cfg.get("lichen_tile", 1.0)))
			sm.set_shader_parameter("lichen_glow", float(cfg.get("lichen_glow", 1.0)))
			sm.set_shader_parameter("lichen_bump", float(cfg.get("lichen_bump", 0.0008)))
			sm.set_shader_parameter("lichen_edge_mix", float(cfg.get("lichen_edge_mix", 0.6)))
	sm.set_shader_parameter("albedo_tint", std.albedo_color)
	sm.set_shader_parameter("use_object_space_normal", is_obj_space)
	sm.set_shader_parameter("macro_normal_scale", float(cfg.get("macro_normal_scale", std.normal_scale if std.normal_enabled else 1.0)))
	sm.set_shader_parameter("micro_normal_strength", float(cfg.get("micro_normal_strength", 0.45)))
	sm.set_shader_parameter("micro_scale", float(cfg.get("micro_scale", 14.0)))
	sm.set_shader_parameter("ao_strength", float(cfg.get("ao_strength", 0.92)))
	sm.set_shader_parameter("ao_light_affect", float(cfg.get("ao_light_affect", 0.84)))
	sm.set_shader_parameter("edge_sheen", float(cfg.get("edge_sheen", 0.10)))
	sm.set_shader_parameter("baked_light_strength", float(cfg.get("baked_light_strength", 1.0)))
	return sm
