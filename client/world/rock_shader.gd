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
static var _cached_frond_shader: Shader
static var _cached_baffle_shader: Shader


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

// High-resolution triplanar Turing lichen + coarse 45/90-degree colony mask (zero floating overlay mesh!)
uniform sampler2D tex_lichen_tile : hint_default_black, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D tex_lichen_mask : hint_default_black, filter_linear_mipmap_anisotropic, repeat_enable;
uniform bool use_lichen = false;
uniform float lichen_strength : hint_range(0.0, 1.5) = 1.0;
uniform float lichen_threshold : hint_range(0.1, 0.9) = 0.44;
uniform float lichen_tile_m : hint_range(0.1, 1.5) = 0.38;
uniform float lichen_rim_glow : hint_range(0.0, 3.0) = 0.70;
uniform vec4 lichen_color : source_color = vec4(0.54, 0.60, 0.53, 1.0);
uniform vec4 lichen_rim_color : source_color = vec4(0.20, 0.88, 0.80, 1.0);

// Dual-channel independently dimmable baked bounce (R=warm baffle cove, G=cool frond crevice, B=lichen fill)
uniform bool use_dual_bounce = false;
uniform vec4 warm_cove_color : source_color = vec4(1.0, 0.76, 0.48, 1.0);
uniform float warm_cove_strength : hint_range(0.0, 4.0) = 0.75;
uniform vec4 frond_bounce_color : source_color = vec4(0.20, 0.82, 0.92, 1.0);
uniform float frond_bounce_strength : hint_range(0.0, 4.0) = 0.90;

uniform vec4 albedo_tint : source_color = vec4(1.0, 1.0, 1.0, 1.0);
uniform bool use_object_space_normal = false;
uniform float macro_normal_scale : hint_range(0.0, 2.5) = 1.0;
uniform float micro_normal_strength : hint_range(0.0, 1.5) = 0.45;
uniform float micro_scale : hint_range(2.0, 60.0) = 14.0;
uniform float ao_strength : hint_range(0.0, 1.0) = 0.92;
uniform float ao_light_affect : hint_range(0.0, 1.0) = 0.84;
uniform float edge_sheen : hint_range(0.0, 0.5) = 0.10;
uniform float baked_light_strength : hint_range(0.0, 3.0) = 1.0;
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

// Triplanar high-res organic Turing lichen tile: R=thallus ridge height, G=crust grain, B=ridge normal slope X, A=ridge normal slope Y
vec4 sample_lichen_triplanar(vec3 wp, vec3 n) {
	vec3 w = pow(abs(n), vec3(4.0));
	w /= max(w.x + w.y + w.z, 1e-5);
	float s = 1.0 / max(lichen_tile_m, 0.05);
	vec4 sx = texture(tex_lichen_tile, wp.zy * s);
	vec4 sy = texture(tex_lichen_tile, wp.xz * s + 0.29);
	vec4 sz = texture(tex_lichen_tile, wp.xy * s + 0.61);
	return sx * w.x + sy * w.y + sz * w.z;
}

vec3 lichen_normal_perturb(vec3 wp, vec3 n) {
	vec3 w = pow(abs(n), vec3(4.0));
	w /= max(w.x + w.y + w.z, 1e-5);
	float s = 1.0 / max(lichen_tile_m, 0.05);
	vec2 gx = texture(tex_lichen_tile, wp.zy * s).ba * 2.0 - 1.0;
	vec2 gy = texture(tex_lichen_tile, wp.xz * s + 0.29).ba * 2.0 - 1.0;
	vec2 gz = texture(tex_lichen_tile, wp.xy * s + 0.61).ba * 2.0 - 1.0;
	return w.x * vec3(0.0, gx.y, gx.x) + w.y * vec3(gy.x, 0.0, gy.y) + w.z * vec3(gz.x, gz.y, 0.0);
}

void vertex() {
	v_world_pos = (MODEL_MATRIX * vec4(VERTEX, 1.0)).xyz;
	v_world_nrm = normalize(MODEL_NORMAL_MATRIX * NORMAL);
}

void fragment() {
	vec3 alb = texture(tex_albedo, UV).rgb * albedo_tint.rgb;
	vec3 orm = texture(tex_orm, UV).rgb;
	vec3 raw_emis = texture(tex_emissive, UV).rgb;
	vec3 baked_emis = raw_emis * baked_light_strength;
	if (use_dual_bounce) {
		baked_emis = (
			raw_emis.r * warm_cove_color.rgb * warm_cove_strength +
			raw_emis.g * frond_bounce_color.rgb * frond_bounce_strength +
			raw_emis.b * lichen_rim_color.rgb * lichen_rim_glow * 0.40
		) * baked_light_strength;
	}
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
		float lich_cov = 0.0;
		float lich_rim = 0.0;
		vec3 lich_alb = lichen_color.rgb;
		if (debug_view == 0 && use_lichen && lichen_strength > 0.001) {
			vec3 lmask = texture(tex_lichen_mask, UV).rgb;
			vec4 ltile = sample_lichen_triplanar(v_world_pos, n_w);
			float r_turing = ltile.r;
			float r_grain = ltile.g;
			// Coarse 45/90 Manhattan-guided macro colony mask modulated by crisp organic Turing thallus ridges
			float m_val = lmask.r + (r_turing - 0.44) * 0.24;
			lich_cov = smoothstep(lichen_threshold - 0.025, lichen_threshold + 0.045, m_val) * smoothstep(0.08, 0.20, lmask.r) * clamp(lichen_strength, 0.0, 1.0);
			float ridge_shade = mix(0.46, 1.16, smoothstep(0.18, 0.85, r_turing));
			float crust_var = 0.88 + 0.24 * r_grain;
			vec3 tone_shift = mix(vec3(0.92, 0.96, 0.94), vec3(1.06, 1.02, 0.92), lmask.g);
			lich_alb = lichen_color.rgb * tone_shift * ridge_shade * crust_var * (0.68 + 0.32 * ao);
			// Crisp velvety ridge normal perturbation inside colony
			vec3 ln_p = lichen_normal_perturb(v_world_pos, n_w);
			n_w = normalize(n_w + ln_p * (0.72 * lich_cov));
			// Delicate growing outer rim + sparse bright raised nodes
			float rim_band = exp(-pow((m_val - (lichen_threshold + 0.022)) / 0.036, 2.0)) * smoothstep(0.22, 0.65, r_turing) * smoothstep(0.14, 0.28, lmask.r);
			float nodes = smoothstep(0.84, 0.96, r_grain) * smoothstep(0.62, 0.85, r_turing) * lich_cov * 0.55;
			lich_rim = (rim_band * 1.15 + nodes) * clamp(lichen_strength, 0.0, 1.0);
		}
		if (debug_view == 4) {
			ALBEDO = n_w * 0.5 + 0.5;
			ROUGHNESS = 0.9;
			SPECULAR = 0.1;
			AO = 1.0;
		} else {
			float edge_hi = clamp((curv - 0.53) * 2.4, 0.0, 1.0);
			float cleft_lo = clamp((0.46 - curv) * 2.4, 0.0, 1.0);
			vec3 rock_alb = alb * ((debug_view == 0) ? grain_tint : 1.0);
			ALBEDO = mix(rock_alb, lich_alb, lich_cov);
			float rock_r = clamp(rough_base + ((debug_view == 0) ? rough_mod : 0.0) - edge_sheen * 0.45 * edge_hi + 0.08 * cleft_lo, 0.68, 0.98);
			ROUGHNESS = mix(rock_r, 0.93, lich_cov);
			SPECULAR = mix(clamp(0.24 + 0.10 * edge_hi, 0.14, 0.42), 0.14, lich_cov);
			METALLIC = 0.0;
			AO = mix(ao, mix(0.65, 1.0, ao), lich_cov * 0.5);
			AO_LIGHT_AFFECT = ao_light_affect;
			EMISSION = baked_emis + lichen_rim_color.rgb * (lich_rim * lichen_rim_glow);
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


const FROND_SHADER_CODE := """
shader_type spatial;
render_mode blend_mix, depth_draw_opaque, cull_disabled, diffuse_burley, specular_schlick_ggx;

// tex_sdf: R=SDF (0.5=edge, >0.5 inside), G=midrib+tip glow mask, B=blade bevel thickness, A=base-to-tip gradient
uniform sampler2D tex_sdf : filter_linear_mipmap_anisotropic, repeat_disable;
uniform sampler2D tex_normal : hint_normal, filter_linear_mipmap_anisotropic, repeat_disable;
uniform vec4 base_color : source_color = vec4(0.18, 0.44, 0.48, 1.0);
uniform vec4 tip_color : source_color = vec4(0.45, 0.85, 0.92, 1.0);
uniform vec4 glow_color : source_color = vec4(0.24, 0.86, 0.96, 1.0);
uniform float glow_strength : hint_range(0.0, 4.0) = 0.95;
uniform float cutoff : hint_range(0.2, 0.8) = 0.50;

void fragment() {
	vec4 d = texture(tex_sdf, UV);
	float sdf = d.r;
	float glow_mask = d.g;
	float thick = d.b;
	float grad = d.a;

	float aa = max(fwidth(sdf), 0.004);
	float alpha = smoothstep(cutoff - aa, cutoff + aa, sdf);
	if (alpha < 0.12) {
		discard;
	}
	vec3 col = mix(base_color.rgb, tip_color.rgb, grad * 0.72 + thick * 0.28);
	ALBEDO = col;
	ROUGHNESS = mix(0.55, 0.28, thick);
	SPECULAR = 0.48;
	METALLIC = 0.0;
	BACKLIGHT = tip_color.rgb * 0.42;
	NORMAL_MAP = texture(tex_normal, UV).rgb;
	NORMAL_MAP_DEPTH = 0.85;
	EMISSION = glow_color.rgb * (glow_mask * glow_strength);
	ALPHA = alpha;
	ALPHA_SCISSOR_THRESHOLD = 0.35;
}
"""


const BAFFLE_SHADER_CODE := """
shader_type spatial;
render_mode blend_mix, depth_draw_opaque, cull_back, diffuse_burley, specular_schlick_ggx;

// Solid matte non-porous shelf-coral / bracket-mushroom acoustic baffle shader.
// tex_orm: R=AO (deep gill flutes & terrace creases), G=roughness, B=warm root cove glow mask
uniform sampler2D tex_albedo : source_color, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D tex_normal : hint_normal, filter_linear_mipmap_anisotropic, repeat_enable;
uniform sampler2D tex_orm : hint_default_white, filter_linear_mipmap_anisotropic, repeat_enable;
uniform vec4 albedo_tint : source_color = vec4(0.96, 0.93, 0.88, 1.0);
uniform vec4 cove_glow_color : source_color = vec4(1.0, 0.76, 0.48, 1.0);
uniform float cove_glow_strength : hint_range(0.0, 4.0) = 0.65;
uniform float normal_depth : hint_range(0.0, 2.0) = 1.15;

void fragment() {
	vec3 alb = texture(tex_albedo, UV).rgb * albedo_tint.rgb;
	vec3 orm = texture(tex_orm, UV).rgb;
	ALBEDO = alb;
	ROUGHNESS = clamp(orm.g, 0.58, 0.96);
	SPECULAR = 0.22;
	METALLIC = 0.0;
	AO = mix(1.0, orm.r, 0.88);
	AO_LIGHT_AFFECT = 0.72;
	NORMAL_MAP = texture(tex_normal, UV).rgb;
	NORMAL_MAP_DEPTH = normal_depth;
	EMISSION = cove_glow_color.rgb * (orm.b * cove_glow_strength);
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


static func get_frond_shader() -> Shader:
	if _cached_frond_shader == null:
		_cached_frond_shader = Shader.new()
		_cached_frond_shader.code = FROND_SHADER_CODE
	return _cached_frond_shader


static func get_baffle_shader() -> Shader:
	if _cached_baffle_shader == null:
		_cached_baffle_shader = Shader.new()
		_cached_baffle_shader.code = BAFFLE_SHADER_CODE
	return _cached_baffle_shader


static func _set_color_cfg(sm: ShaderMaterial, cfg: Dictionary, key: String) -> void:
	if cfg.has(key) and cfg[key] is Array and (cfg[key] as Array).size() >= 3:
		var c: Array = cfg[key]
		sm.set_shader_parameter(key, Color(float(c[0]), float(c[1]), float(c[2])))


static func from_standard_material(std: BaseMaterial3D, cfg: Dictionary, mipped_cb: Callable, textures: Array = []) -> ShaderMaterial:
	var kind := str(cfg.get("shader", "rock_fracture"))
	if kind == "filigree_sdf":
		var fm := ShaderMaterial.new()
		fm.resource_name = std.resource_name
		fm.shader = get_filigree_shader()
		var t_sdf := mipped_cb.call(std.albedo_texture, false) as Texture2D
		if t_sdf != null:
			fm.set_shader_parameter("tex_sdf", t_sdf)
		_set_color_cfg(fm, cfg, "glow_color")
		fm.set_shader_parameter("glow_strength", float(cfg.get("glow_strength", 0.85)))
		fm.set_shader_parameter("cutoff", float(cfg.get("cutoff", 0.50)))
		return fm
	if kind == "frond_sdf":
		var frm := ShaderMaterial.new()
		frm.resource_name = std.resource_name
		frm.shader = get_frond_shader()
		var t_fsdf := mipped_cb.call(std.albedo_texture, false) as Texture2D
		var t_fnrm := mipped_cb.call(std.normal_texture, true) as Texture2D
		if t_fsdf != null:
			frm.set_shader_parameter("tex_sdf", t_fsdf)
		if t_fnrm != null:
			frm.set_shader_parameter("tex_normal", t_fnrm)
		_set_color_cfg(frm, cfg, "base_color")
		_set_color_cfg(frm, cfg, "tip_color")
		_set_color_cfg(frm, cfg, "glow_color")
		frm.set_shader_parameter("glow_strength", float(cfg.get("glow_strength", 0.95)))
		frm.set_shader_parameter("cutoff", float(cfg.get("cutoff", 0.50)))
		return frm
	if kind == "baffle_coral":
		var bm := ShaderMaterial.new()
		bm.resource_name = std.resource_name
		bm.shader = get_baffle_shader()
		var t_balb := mipped_cb.call(std.albedo_texture, false) as Texture2D
		var t_bnrm := mipped_cb.call(std.normal_texture, true) as Texture2D
		var raw_borm: Texture2D = std.ao_texture if std.ao_texture != null else std.roughness_texture
		var t_borm := mipped_cb.call(raw_borm, false) as Texture2D
		if t_balb != null:
			bm.set_shader_parameter("tex_albedo", t_balb)
		if t_bnrm != null:
			bm.set_shader_parameter("tex_normal", t_bnrm)
		if t_borm != null:
			bm.set_shader_parameter("tex_orm", t_borm)
		_set_color_cfg(bm, cfg, "albedo_tint")
		_set_color_cfg(bm, cfg, "cove_glow_color")
		bm.set_shader_parameter("cove_glow_strength", float(cfg.get("cove_glow_strength", 0.65)))
		bm.set_shader_parameter("normal_depth", float(cfg.get("normal_depth", 1.15)))
		return bm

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

	# Optional high-res triplanar Turing lichen + UV1 coarse 45/90 colony mask
	var lti := int(cfg.get("lichen_tile", -1))
	var lmi := int(cfg.get("lichen_mask", -1))
	if lti >= 0 and lti < textures.size() and lmi >= 0 and lmi < textures.size():
		var t_lt := mipped_cb.call(textures[lti], false) as Texture2D
		var t_lm := mipped_cb.call(textures[lmi], false) as Texture2D
		if t_lt != null and t_lm != null:
			sm.set_shader_parameter("tex_lichen_tile", t_lt)
			sm.set_shader_parameter("tex_lichen_mask", t_lm)
			sm.set_shader_parameter("use_lichen", true)
			sm.set_shader_parameter("lichen_strength", float(cfg.get("lichen_strength", 1.0)))
			sm.set_shader_parameter("lichen_threshold", float(cfg.get("lichen_threshold", 0.44)))
			sm.set_shader_parameter("lichen_tile_m", float(cfg.get("lichen_tile_m", 0.38)))
			sm.set_shader_parameter("lichen_rim_glow", float(cfg.get("lichen_rim_glow", 0.70)))
			_set_color_cfg(sm, cfg, "lichen_color")
			_set_color_cfg(sm, cfg, "lichen_rim_color")

	if bool(cfg.get("use_dual_bounce", false)):
		sm.set_shader_parameter("use_dual_bounce", true)
		_set_color_cfg(sm, cfg, "warm_cove_color")
		sm.set_shader_parameter("warm_cove_strength", float(cfg.get("warm_cove_strength", 0.75)))
		_set_color_cfg(sm, cfg, "frond_bounce_color")
		sm.set_shader_parameter("frond_bounce_strength", float(cfg.get("frond_bounce_strength", 0.90)))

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
