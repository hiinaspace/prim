// liltoon_common.gdshaderinc
//
// Shared uniform declarations + helper functions for the liltoon-godot
// shader family. Included by every per-variant .gdshader (opaque/cutout/
// trans/trans_zwrite × cull/cull_off). Cannot include shader_type or
// render_mode -- those go in the per-variant .gdshader.
//
// Uniform naming intentionally mirrors Unity lilToon so the importer can set
// shader_parameter/_Color etc. directly from parsed .mat YAML without a
// remap step. Defaults loosely follow lilToon's inspector defaults.
//
// Phase 2 scope: MVP-6 uniforms are declared so .tres files round-trip
// cleanly; shadow/outline/normal-map paths are currently wired up. Features
// gated by _Use* floats default to off.


group_uniforms Base;
// ---------------- Main color + UV ----------------
uniform vec4 _Color : source_color = vec4(1.0, 1.0, 1.0, 1.0);
// Unity/BRP Linear samples imported main color textures through sRGB decode.
uniform sampler2D _MainTex : source_color, hint_default_white;
// Importer flag set when Unity had a main texture assigned. If it is off,
// use white as the sampled texture so tint-only materials match Unity.
uniform float _MainTex_Used : hint_range(0.0, 1.0, 1.0) = 0.0;
// _MainTex_ST.xy = tiling scale, .zw = offset (Unity standard).
uniform vec4 _MainTex_ST = vec4(1.0, 1.0, 0.0, 0.0);
// HSVG = hue shift, saturation scale, value scale, gamma. lilToon applies
// this after main texture sampling and before multiplying _Color.
uniform vec4 _MainTexHSVG = vec4(0.0, 1.0, 1.0, 1.0);
// _MainTex_ScrollRotate.xy = scroll/sec, .z = rotate/sec, .w = anim. Parsed
// for round-trip; UV animation is deferred.
uniform vec4 _MainTex_ScrollRotate = vec4(0.0, 0.0, 0.0, 0.0);


group_uniforms Alpha_Cutout;
// ---------------- Alpha cutout / mask ----------------
uniform float _Cutoff : hint_range(-0.01, 1.0) = 0.5;
uniform float _AlphaMaskMode : hint_range(0.0, 4.0, 1.0) = 0.0;  // 0=off, 1=replace, 2=multiply
uniform sampler2D _AlphaMask : source_color, hint_default_white;
uniform vec4 _AlphaMask_ST = vec4(1.0, 1.0, 0.0, 0.0);
uniform float _AlphaMaskScale : hint_range(-1.0, 1.0) = 1.0;
uniform float _AlphaMaskValue : hint_range(-1.0, 1.0) = 0.0;
uniform float _AlphaToMask : hint_range(0.0, 1.0, 1.0) = 0.0;


group_uniforms Shadow;
// ---------------- Shadow (toon shadow band) ----------------
uniform float _UseShadow : hint_range(0.0, 1.0, 1.0) = 0.0;
uniform vec4 _ShadowColor : source_color = vec4(0.82, 0.76, 0.85, 1.0);
uniform float _ShadowColorType : hint_range(0.0, 1.0, 1.0) = 0.0;
// Unity/BRP Linear samples imported shadow color textures through sRGB decode.
uniform sampler2D _ShadowColorTex : source_color, hint_default_white;
uniform float _ShadowColorTex_Used : hint_range(0.0, 1.0, 1.0) = 0.0;
uniform float _ShadowStrength : hint_range(0.0, 1.0) = 1.0;
uniform sampler2D _ShadowStrengthMask : source_color, hint_default_white;
uniform float _ShadowMainStrength : hint_range(0.0, 1.0) = 0.0;
uniform vec4 _ShadowBorderColor : source_color = vec4(1.0, 0.0, 0.0, 1.0);
// -1 means "infer from _UseShadow" for older imports that do not have this
// parameter saved yet. Reimports set lilToon's explicit _ShadowReceive.
uniform float _ShadowReceive : hint_range(-1.0, 1.0, 1.0) = -1.0;
uniform float _ShadowBorder : hint_range(0.0, 1.0) = 0.5;
uniform float _ShadowBlur : hint_range(0.0, 1.0) = 0.1;
uniform float _ShadowBorderRange : hint_range(0.0, 1.0) = 0.0;
uniform vec4 _Shadow2ndColor : source_color = vec4(0.7, 0.6, 0.7, 0.0);
uniform sampler2D _Shadow2ndColorTex : source_color, hint_default_white;
uniform float _Shadow2ndColorTex_Used : hint_range(0.0, 1.0, 1.0) = 0.0;
uniform float _Shadow2ndReceive : hint_range(0.0, 1.0, 1.0) = 0.0;
uniform float _Shadow2ndBorder : hint_range(0.0, 1.0) = 0.45;
uniform float _Shadow2ndBlur : hint_range(0.0, 1.0) = 0.1;
uniform float _BackfaceForceShadow : hint_range(0.0, 1.0) = 0.0;
uniform float _AAStrength : hint_range(0.0, 4.0) = 1.0;
uniform float _FlipNormal : hint_range(0.0, 1.0, 1.0) = 0.0;
varying float lt_front_facing;


group_uniforms Normal_Maps;
// ---------------- Normal maps ----------------
uniform float _UseBumpMap : hint_range(0.0, 1.0, 1.0) = 0.0;
uniform sampler2D _BumpMap : hint_normal;
uniform vec4 _BumpMap_ST = vec4(1.0, 1.0, 0.0, 0.0);
uniform float _BumpScale : hint_range(0.0, 2.0) = 1.0;
uniform float _UseBump2ndMap : hint_range(0.0, 1.0, 1.0) = 0.0;
uniform sampler2D _Bump2ndMap : hint_normal;
uniform vec4 _Bump2ndMap_ST = vec4(1.0, 1.0, 0.0, 0.0);
uniform float _Bump2ndScale : hint_range(0.0, 2.0) = 1.0;
uniform sampler2D _Bump2ndScaleMask : source_color, hint_default_white;
uniform vec4 _Bump2ndScaleMask_ST = vec4(1.0, 1.0, 0.0, 0.0);


group_uniforms MatCap;
// ---------------- MatCap ----------------
uniform float _UseMatCap : hint_range(0.0, 1.0, 1.0) = 0.0;
uniform sampler2D _MatCapTex : source_color, hint_default_white;
uniform vec4 _MatCapTex_ST = vec4(1.0, 1.0, 0.0, 0.0);
uniform vec4 _MatCapColor : source_color = vec4(1.0, 1.0, 1.0, 1.0);
uniform float _MatCapBlend : hint_range(0.0, 1.0) = 1.0;
uniform sampler2D _MatCapBlendMask : source_color, hint_default_white;
uniform vec4 _MatCapBlendMask_ST = vec4(1.0, 1.0, 0.0, 0.0);
uniform vec4 _MatCapBlendUV1 = vec4(0.0, 0.0, 0.0, 0.0);
uniform float _MatCapEnableLighting : hint_range(0.0, 1.0) = 1.0;
uniform float _MatCapShadowMask : hint_range(0.0, 1.0) = 0.0;
uniform float _MatCapMainStrength : hint_range(0.0, 1.0) = 0.0;
uniform float _MatCapBlendMode : hint_range(0.0, 3.0, 1.0) = 1.0;
uniform float _MatCapZRotCancel : hint_range(0.0, 1.0, 1.0) = 1.0;
uniform float _MatCapPerspective : hint_range(0.0, 1.0) = 1.0;
uniform float _MatCapVRParallaxStrength : hint_range(0.0, 1.0) = 1.0;
uniform float _MatCapLod : hint_range(0.0, 10.0) = 0.0;


group_uniforms Rim;
// ---------------- Rim ----------------
uniform float _UseRim : hint_range(0.0, 1.0, 1.0) = 0.0;
uniform vec4 _RimColor : source_color = vec4(1.0, 1.0, 1.0, 1.0);
uniform sampler2D _RimColorTex : source_color, hint_default_white;
uniform float _RimMainStrength : hint_range(0.0, 1.0) = 0.0;
uniform float _RimNormalStrength : hint_range(0.0, 1.0) = 1.0;
uniform float _RimBorder : hint_range(0.0, 1.0) = 0.5;
uniform float _RimBlur : hint_range(0.0, 1.0) = 0.1;
uniform float _RimFresnelPower : hint_range(0.01, 10.0) = 3.5;
uniform float _RimEnableLighting : hint_range(0.0, 1.0) = 1.0;
uniform float _RimShadowMask : hint_range(0.0, 1.0) = 0.5;
uniform float _RimBackfaceMask : hint_range(0.0, 1.0, 1.0) = 1.0;
uniform float _RimApplyTransparency : hint_range(0.0, 1.0, 1.0) = 1.0;
uniform float _RimBlendMode : hint_range(0.0, 3.0, 1.0) = 1.0;
uniform float _RimVRParallaxStrength : hint_range(0.0, 1.0) = 0.0;


group_uniforms Backlight;
// ---------------- Backlight ----------------
uniform float _UseBacklight : hint_range(0.0, 1.0, 1.0) = 0.0;
uniform vec4 _BacklightColor : source_color = vec4(0.85, 0.8, 0.7, 1.0);
uniform sampler2D _BacklightColorTex : source_color, hint_default_white;
uniform float _BacklightMainStrength : hint_range(0.0, 1.0) = 0.0;
uniform float _BacklightNormalStrength : hint_range(0.0, 1.0) = 1.0;
uniform float _BacklightBorder : hint_range(0.0, 1.0) = 0.35;
uniform float _BacklightBlur : hint_range(0.0, 1.0) = 0.1;
uniform float _BacklightDirectivity : hint_range(0.01, 10.0) = 5.0;
uniform float _BacklightViewStrength : hint_range(0.0, 1.0) = 1.0;
uniform float _BacklightReceiveShadow : hint_range(0.0, 1.0, 1.0) = 1.0;
uniform float _BacklightBackfaceMask : hint_range(0.0, 1.0, 1.0) = 1.0;


group_uniforms Rendering;
// ---------------- Round-trip-only flags (no shader effect here) ----------------
// These are advisory or handled via render_mode in the parent .gdshader; we
// declare them so the importer's set_shader_parameter calls round-trip.
uniform float _Cull : hint_range(0.0, 2.0, 1.0) = 2.0;
uniform float _ZWrite : hint_range(0.0, 1.0, 1.0) = 1.0;
uniform float _UseOutline : hint_range(0.0, 1.0, 1.0) = 0.0;
uniform float _TransparentMode : hint_range(0.0, 2.0, 1.0) = 0.0;
// Imported Unity outline values are declared on the base material so the
// importer can round-trip them, but Godot renders outlines through next_pass
// materials using liltoon_outline*.gdshader.
uniform vec4 _OutlineColor : source_color = vec4(0.6, 0.56, 0.73, 1.0);
uniform sampler2D _OutlineTex : source_color, hint_default_white;
uniform float _OutlineWidth : hint_range(0.0, 1.0) = 0.08;
uniform sampler2D _OutlineWidthMask : source_color, hint_default_white;


group_uniforms Lighting;
// ---------------- Light color correction ----------------
uniform float _AsUnlit : hint_range(0.0, 1.0) = 0.0;
uniform float _LightMinLimit : hint_range(0.0, 1.0) = 0.05;
uniform float _LightMaxLimit : hint_range(0.0, 10.0) = 1.0;
uniform float _MonochromeLighting : hint_range(0.0, 1.0) = 0.0;


group_uniforms Godot_Compatibility;
// ---------------- Godot behavior controls ----------------
// Diagnostic/default-off approximation of OpenLit's flat ambient SH direct
// term. In Unity BRP, OpenLit adds the SH max/direct value to directLight
// before lilToon's light correction. Godot does not expose that value to
// light(), so captures can inject a measured scene ambient here.
uniform vec3 _GodotOpenLitAmbientColor = vec3(0.0, 0.0, 0.0);
// Diagnostic/default-off OpenLit fallback direction for zero direct-light
// energy. Set to normalize(vec3(0.001, 0.002, 0.001)) to match BRP OpenLit
// when flat ambient is present but _LightColor0 contributes no direction.
uniform vec3 _GodotOpenLitZeroLightDirection = vec3(0.0, 0.0, 0.0);
// Godot adds this value to ALPHA_SCISSOR_THRESHOLD before AlphaToCoverage.
// Keep the default at zero so lilToon's _Cutoff remains the effective Unity
// cutoff; authors can raise it when they explicitly want a softer Godot edge.
uniform float _GodotAlphaAntialiasingEdge : hint_range(0.0, 1.0) = 0.0;

group_uniforms;

// ================================================================
// Helpers
// ================================================================

#include "res://addons/liltoon_godot/shaders/liltoon_space_common.gdshaderinc"

// lilToon's tooning ramp (linear, NOT smoothstep). Maps `value` to [0, 1]
// via a linear ramp centered at `border` with full width `blur`.
//
// Matches lil_common_functions.hlsl::lilTooningNoSaturateScale + saturate
// wrapper, modulo the fwidth-based AA term which we skip (minor visual
// quality on still images, can revisit).
float lt_tooning(float value, float border, float blur) {
	float border_min = clamp(border - blur * 0.5, 0.0, 1.0);
	float border_max = clamp(border + blur * 0.5, 0.0, 1.0);
	float aa_width = fwidth(value) * max(_AAStrength, 0.0);
	return clamp((value - border_min) / max(border_max - border_min + aa_width, 1e-5), 0.0, 1.0);
}


float lt_tooning_range(float value, float border, float blur, float border_range) {
	float border_min = clamp(border - blur * 0.5 - border_range, 0.0, 1.0);
	float border_max = clamp(border + blur * 0.5, 0.0, 1.0);
	float aa_width = fwidth(value) * max(_AAStrength, 0.0);
	return clamp((value - border_min) / max(border_max - border_min + aa_width, 1e-5), 0.0, 1.0);
}


// Sample the main texture * main color at the given UV.
vec3 lt_hsv_to_rgb(vec3 hsv) {
	vec3 rgb = clamp(abs(fract(hsv.x + vec3(1.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0 - 3.0) - 1.0, vec3(0.0), vec3(1.0));
	return hsv.z - hsv.z * hsv.y + hsv.z * hsv.y * rgb;
}


vec3 lt_rgb_to_hsv(vec3 c) {
	vec4 p = (c.b > c.g) ? vec4(c.bg, -1.0, 2.0 / 3.0) : vec4(c.gb, 0.0, -1.0 / 3.0);
	vec4 q = (p.x > c.r) ? vec4(p.xyw, c.r) : vec4(c.r, p.yzx);
	float d = q.x - min(q.w, q.y);
	float e = 1.0e-10;
	return vec3(abs(q.z + (q.w - q.y) / (6.0 * d + e)), d / (q.x + e), q.x);
}


vec3 lt_tone_correction(vec3 c, vec4 hsvg) {
	c = pow(abs(c), vec3(hsvg.w));
	vec3 hsv = lt_rgb_to_hsv(c);
	hsv = vec3(hsv.x + hsvg.x, clamp(hsv.y * hsvg.y, 0.0, 1.0), clamp(hsv.z * hsvg.z, 0.0, 1.0));
	return lt_hsv_to_rgb(hsv);
}


vec4 lt_base_color(vec2 uv) {
	vec2 main_uv = uv * _MainTex_ST.xy + _MainTex_ST.zw;
	vec4 base = mix(vec4(1.0), texture(_MainTex, main_uv), step(0.5, _MainTex_Used));
	base.rgb = lt_tone_correction(base.rgb, _MainTexHSVG);
	return base * _Color;
}


vec2 lt_transform_uv(vec2 uv, vec4 st) {
	return uv * st.xy + st.zw;
}


vec3 lt_unpack_normal_map(vec4 normal_tex, float scale) {
	vec2 xy = normal_tex.rg * 2.0 - 1.0;
	xy *= scale;
	float z = sqrt(max(0.0, 1.0 - dot(xy, xy)));
	return vec3(xy, z);
}


vec3 lt_blend_normal(vec3 dst_normal, vec3 src_normal) {
	return vec3(dst_normal.xy + src_normal.xy, dst_normal.z * src_normal.z);
}


vec3 lt_ortho_normalize(vec3 tangent, vec3 normal) {
	vec3 projected = tangent - normal * dot(tangent, normal);
	float len_sq = dot(projected, projected);
	if (len_sq < 1e-5) {
		projected = abs(normal.y) < 0.99 ? vec3(0.0, 1.0, 0.0) : vec3(1.0, 0.0, 0.0);
		projected -= normal * dot(projected, normal);
		len_sq = max(dot(projected, projected), 1e-5);
	}
	return projected * inversesqrt(len_sq);
}


vec4 lt_normal_map_data(vec2 uv) {
	vec3 tangent_normal = vec3(0.0, 0.0, 1.0);
	float enabled = 0.0;

	if (_UseBumpMap > 0.5) {
		vec2 bump_uv = lt_transform_uv(uv, _BumpMap_ST);
		tangent_normal = lt_unpack_normal_map(texture(_BumpMap, bump_uv), _BumpScale);
		enabled = 1.0;
	}

	if (_UseBump2ndMap > 0.5) {
		vec2 bump2_uv = lt_transform_uv(uv, _Bump2ndMap_ST);
		vec2 mask_uv = lt_transform_uv(uv, _Bump2ndScaleMask_ST);
		float bump2_scale = _Bump2ndScale * texture(_Bump2ndScaleMask, mask_uv).r;
		vec3 bump2_normal = lt_unpack_normal_map(texture(_Bump2ndMap, bump2_uv), bump2_scale);
		tangent_normal = enabled > 0.5 ? lt_blend_normal(tangent_normal, bump2_normal) : bump2_normal;
		enabled = 1.0;
	}

	tangent_normal = normalize(tangent_normal);
	return vec4(tangent_normal.xy * 0.5 + 0.5, 1.0, enabled);
}


float lt_shadow_receive() {
	if (_ShadowReceive >= 0.0) {
		return clamp(_ShadowReceive, 0.0, 1.0);
	}
	return _UseShadow > 0.5 ? 1.0 : 0.0;
}


vec3 lt_apply_flip_normal(vec3 n) {
	float facing_signed = lt_front_facing * 2.0 - 1.0;
	if (facing_signed < (_FlipNormal - 1.0)) {
		return -n;
	}
	return n;
}


vec4 lt_optional_texture(sampler2D tex, vec2 uv, float is_used) {
	vec4 sample_col = texture(tex, uv);
	return vec4(sample_col.rgb, sample_col.a * clamp(is_used, 0.0, 1.0));
}


float lt_linear_to_srgb_channel(float c) {
	return clamp(1.055 * pow(abs(c), 0.416666667) - 0.055, 0.0, 1.0);
}


vec3 lt_linear_to_srgb(vec3 c) {
	return vec3(
		lt_linear_to_srgb_channel(c.r),
		lt_linear_to_srgb_channel(c.g),
		lt_linear_to_srgb_channel(c.b)
	);
}


vec4 lt_shadow_lut_uv(vec3 base, out float factor) {
	vec3 col = lt_linear_to_srgb(base);
	vec3 res = vec3(16.0, 1.0, 16.0);
	vec3 res_inv = vec3(1.0, -1.0, 1.0) / res;
	vec3 col2 = (col - col * res_inv.z) + 0.5 * res_inv.z;
	vec2 b_pair = clamp(col2.b + res_inv.z * vec2(-0.5, 0.5), vec2(0.0), vec2(1.0));
	vec4 b2 = b_pair.xxyy * res.zyzy;
	vec4 b3 = floor(b2);
	factor = abs(b2.x - b3.x);
	return vec4(0.0, 1.0, 0.0, 1.0) + (col2.rgrg + b3) * res_inv.xyxy;
}


vec4 lt_shadow_color_texture(sampler2D tex, vec2 uv, vec3 base, float is_used) {
	vec4 sample_col;
	if (_ShadowColorType > 0.5) {
		float lut_factor = 0.0;
		vec4 lut_uv = lt_shadow_lut_uv(base, lut_factor);
		sample_col = mix(
			textureLod(tex, lut_uv.xy, 0.0),
			textureLod(tex, lut_uv.zw, 0.0),
			lut_factor
		);
	} else {
		sample_col = texture(tex, uv);
	}
	return vec4(sample_col.rgb, sample_col.a * clamp(is_used, 0.0, 1.0));
}


float lt_gray(vec3 color) {
	return dot(color, vec3(0.299, 0.587, 0.114));
}


vec3 lt_correct_light_color(vec3 color) {
	vec3 corrected = clamp(color, vec3(_LightMinLimit), vec3(_LightMaxLimit));
	corrected = mix(corrected, vec3(lt_gray(corrected)), clamp(_MonochromeLighting, 0.0, 1.0));
	return mix(corrected, vec3(1.0), clamp(_AsUnlit, 0.0, 1.0));
}


// Compute the shadow band ramp for a single light's direction.
//   N, L: surface normal and light direction (both normalized).
//   border, blur: the tooning ramp parameters.
// Uses half-Lambert input (dot * 0.5 + 0.5) so the ramp lives in [0, 1]
// even when the surface back-faces the light, matching lilToon's
// `saturate(dot(L, N) * 0.5 + 0.5)` at lil_common_frag.hlsl:948.
// Returns 0 = full shadow, 1 = fully lit, linear ramp between.
float lt_shadow_ramp(vec3 N, vec3 L, float border, float blur) {
	float n_dot_l_half = lt_half_lambert(N, L);
	return lt_tooning(n_dot_l_half, border, blur);
}


vec3 lt_rim_light(vec3 N, vec3 V, vec3 base, vec3 light_color, float shadow_mix, vec2 uv) {
	if (_UseRim < 0.5) {
		return vec3(0.0);
	}

	float nv_abs = abs(dot(N, V));
	float rim = pow(clamp(1.0 - nv_abs, 0.0, 1.0), max(_RimFresnelPower, 0.01));
	float facing_signed = lt_front_facing * 2.0 - 1.0;
	if (facing_signed < (_RimBackfaceMask - 1.0)) {
		rim = 0.0;
	}
	rim = lt_tooning(rim, _RimBorder, _RimBlur);
	rim *= mix(1.0, clamp(shadow_mix, 0.0, 1.0), clamp(_RimShadowMask, 0.0, 1.0));
	rim *= _RimColor.a;

	vec3 rim_color = _RimColor.rgb * texture(_RimColorTex, uv).rgb;
	rim_color = mix(rim_color, rim_color * base, clamp(_RimMainStrength, 0.0, 1.0));

	// MVP-6 uses add blend for rim. Preserve the blend-mode uniform, but keep
	// this first pass additive so it matches Sana's active materials without
	// entangling every lilToon blend mode in the per-light path yet.
	vec3 rim_light_color = mix(vec3(1.0), light_color, clamp(_RimEnableLighting, 0.0, 1.0));
	return rim_color * rim_light_color * rim;
}


vec2 lt_matcap_uv(vec3 N, vec3 V, vec2 uv) {
	vec3 matcap_view = normalize(V);
	vec3 bitangent_view = vec3(0.0, 1.0, 0.0);
	bitangent_view = lt_ortho_normalize(bitangent_view, matcap_view);
	vec3 tangent_view = normalize(cross(matcap_view, bitangent_view));
	vec2 normal_uv = vec2(dot(tangent_view, N), dot(bitangent_view, N));
	// Godot's FBX import mirrors the avatar X axis relative to Unity, and
	// Godot/Unity sample texture V in opposite image-space conventions here.
	normal_uv.x = -normal_uv.x;
	normal_uv.y = -normal_uv.y;
	vec2 uv1 = clamp(uv, vec2(0.0), vec2(1.0)) * 2.0 - 1.0;
	vec2 mat_uv = mix(normal_uv, uv1, clamp(_MatCapBlendUV1.xy, vec2(0.0), vec2(1.0)));
	mat_uv = mat_uv * _MatCapTex_ST.xy + _MatCapTex_ST.zw;
	return mat_uv * 0.5 + 0.5;
}


vec3 lt_matcap_light(vec3 N, vec3 V, vec3 base, vec3 light_color, float shadow_mix, vec2 uv) {
	if (_UseMatCap < 0.5) {
		return vec3(0.0);
	}

	vec2 mat_uv = lt_matcap_uv(N, V, uv);
	vec4 matcap_sample = _MatCapColor * textureLod(_MatCapTex, mat_uv, max(_MatCapLod, 0.0));
	vec3 matcap_color = mix(
		matcap_sample.rgb,
		matcap_sample.rgb * base,
		clamp(_MatCapMainStrength, 0.0, 1.0)
	);
	matcap_color = mix(matcap_color, matcap_color * light_color, clamp(_MatCapEnableLighting, 0.0, 1.0));

	vec2 mask_uv = lt_transform_uv(uv, _MatCapBlendMask_ST);
	vec3 mask = texture(_MatCapBlendMask, mask_uv).rgb;
	float matcap_alpha = _MatCapBlend * matcap_sample.a;
	matcap_alpha *= mix(1.0, clamp(shadow_mix, 0.0, 1.0), clamp(_MatCapShadowMask, 0.0, 1.0));

	// Sana's active matcap uses lilToon's Add blend mode. Other blend modes
	// are declared for round-trip and can be wired once we hit a material
	// that needs them.
	return matcap_color * mask * matcap_alpha;
}


vec3 lt_backlight(vec3 N, vec3 L, vec3 V, vec3 base, vec3 light_color, vec2 uv, float attenuation) {
	if (_UseBacklight < 0.5) {
		return vec3(0.0);
	}

	vec4 backlight_color_sample = _BacklightColor * texture(_BacklightColorTex, uv);
	vec3 backlight_color = mix(
		backlight_color_sample.rgb,
		backlight_color_sample.rgb * base,
		clamp(_BacklightMainStrength, 0.0, 1.0)
	);

	float backlight_factor = pow(
		clamp(-dot(V, L) * 0.5 + 0.5, 0.0, 1.0),
		max(_BacklightDirectivity, 0.01)
	);
	vec3 backlight_dir = normalize(-V * clamp(_BacklightViewStrength, 0.0, 1.0) + L);
	float backlight_ln = dot(backlight_dir, N) * 0.5 + 0.5;
	float receive_shadow = mix(
		1.0,
		clamp(attenuation, 0.0, 1.0),
		clamp(_BacklightReceiveShadow, 0.0, 1.0)
	);
	backlight_ln *= receive_shadow;
	backlight_ln = lt_tooning(backlight_ln, _BacklightBorder, _BacklightBlur);

	float backlight = clamp(backlight_factor * backlight_ln, 0.0, 1.0) * backlight_color_sample.a;
	float facing_signed = lt_front_facing * 2.0 - 1.0;
	if (facing_signed < (_BacklightBackfaceMask - 1.0)) {
		backlight = 0.0;
	}
	return backlight_color * light_color * backlight;
}


// Compute final alpha given the main texture's alpha + the alpha mask uniforms.
// lilToon first adjusts the sampled mask:
//   mask = saturate(sample(_AlphaMask).r * _AlphaMaskScale + _AlphaMaskValue)
// Then alphaMaskMode chooses how that adjusted mask combines with base alpha:
//   0 (off)       -> base.a
//   1 (replace)   -> mask
//   2 (multiply)  -> base.a * mask
//   3 (add)       -> saturate(base.a + mask)
//   4 (subtract)  -> saturate(base.a - mask)
float lt_apply_alpha_mask(float base_alpha, vec2 uv) {
	if (_AlphaMaskMode < 0.5) {
		return base_alpha;
	}
	float mask_val = texture(_AlphaMask, uv * _AlphaMask_ST.xy + _AlphaMask_ST.zw).r;
	float alpha_mask = clamp(mask_val * _AlphaMaskScale + _AlphaMaskValue, 0.0, 1.0);
	if (_AlphaMaskMode < 1.5) {
		return alpha_mask;
	}
	if (_AlphaMaskMode < 2.5) {
		return clamp(base_alpha * alpha_mask, 0.0, 1.0);
	}
	if (_AlphaMaskMode < 3.5) {
		return clamp(base_alpha + alpha_mask, 0.0, 1.0);
	}
	if (_AlphaMaskMode < 4.5) {
		return clamp(base_alpha - alpha_mask, 0.0, 1.0);
	}
	return base_alpha;
}


// ================================================================
// Shared vertex() and light() — every variant uses these identically.
// fragment() lives in the per-variant .gdshader because it differs:
//   opaque       -> ALPHA = 1.0
//   cutout       -> discard if alpha < _Cutoff, then ALPHA = 1.0
//   trans*       -> ALPHA = lt_apply_alpha_mask(base.a, UV)
// ================================================================

void vertex() {
	// UV transforms applied per-fragment via lt_base_color to keep this
	// include scope minimal; no vertex-side work needed for the MVP-6
	// feature set.
}


void light() {
	vec3 N = normalize(NORMAL);
	N = lt_apply_flip_normal(N);
	vec3 L = normalize(LIGHT);
	vec3 raw_light_color = LIGHT_COLOR;
	if (LIGHT_IS_DIRECTIONAL) {
		raw_light_color += _GodotOpenLitAmbientColor;
		if (
			dot(LIGHT_COLOR, LIGHT_COLOR) < 0.00000001 &&
			dot(_GodotOpenLitAmbientColor, _GodotOpenLitAmbientColor) > 0.0 &&
			dot(_GodotOpenLitZeroLightDirection, _GodotOpenLitZeroLightDirection) > 0.0
		) {
			// Godot spatial NORMAL/LIGHT are view-space in light(), while the
			// OpenLit compatibility direction is authored in scene space.
			L = lt_scene_dir_to_view(_GodotOpenLitZeroLightDirection, VIEW_MATRIX);
		}
	}
	vec3 light_color = lt_correct_light_color(raw_light_color);

	vec3 contribution;
	float shadow_mix = 1.0;
	if (_UseShadow > 0.5) {
		// lilToon-style toon band. Directional cast-shadow attenuation
		// participates in the ramp instead of zeroing the final light, so
		// received shadows keep the material's toon shadow color.
		float n_dot_l_half = lt_half_lambert(N, L);
		float ramp = lt_tooning(n_dot_l_half, _ShadowBorder, _ShadowBlur);
		float ramp_2nd = lt_tooning(n_dot_l_half, _Shadow2ndBorder, _Shadow2ndBlur);
		float border_ramp = lt_tooning_range(n_dot_l_half, _ShadowBorder, _ShadowBlur, _ShadowBorderRange);
		if (LIGHT_IS_DIRECTIONAL) {
			float shadow_atten = clamp(ATTENUATION, 0.0, 1.0);
			float receive_shadow = mix(1.0, shadow_atten, lt_shadow_receive());
			float receive_shadow_2nd = mix(1.0, shadow_atten, clamp(_Shadow2ndReceive, 0.0, 1.0));
			float lit_1st = n_dot_l_half * receive_shadow;
			float lit_2nd = n_dot_l_half * receive_shadow_2nd;
			ramp = lt_tooning(lit_1st, _ShadowBorder, _ShadowBlur);
			ramp_2nd = lt_tooning(lit_2nd, _Shadow2ndBorder, _Shadow2ndBlur);
			border_ramp = lt_tooning_range(lit_1st, _ShadowBorder, _ShadowBlur, _ShadowBorderRange);
		}
		float backface_shadow = mix(1.0 - clamp(_BackfaceForceShadow, 0.0, 1.0), 1.0, lt_front_facing);
		ramp *= backface_shadow;
		ramp_2nd *= backface_shadow;
		border_ramp *= backface_shadow;
		shadow_mix = ramp;
		vec2 shadow_uv = lt_transform_uv(UV, _MainTex_ST);
		float strength = clamp(_ShadowStrength * texture(_ShadowStrengthMask, shadow_uv).r, 0.0, 1.0);
		float strength_ramp = mix(1.0, ramp, strength);
		vec4 shadow_tex = lt_shadow_color_texture(_ShadowColorTex, shadow_uv, ALBEDO, _ShadowColorTex_Used);
		vec3 indirect_col = mix(ALBEDO, shadow_tex.rgb, shadow_tex.a) * _ShadowColor.rgb;
		vec4 shadow_2nd_tex = lt_shadow_color_texture(_Shadow2ndColorTex, shadow_uv, ALBEDO, _Shadow2ndColorTex_Used);
		vec3 shadow_2nd_col = mix(ALBEDO, shadow_2nd_tex.rgb, shadow_2nd_tex.a) * _Shadow2ndColor.rgb;
		float shadow_2nd_mix = _Shadow2ndColor.a - ramp_2nd * _Shadow2ndColor.a;
		indirect_col = mix(indirect_col, shadow_2nd_col, clamp(shadow_2nd_mix, 0.0, 1.0));
		indirect_col = mix(indirect_col, indirect_col * ALBEDO, clamp(_ShadowMainStrength, 0.0, 1.0));
		vec3 direct_col = ALBEDO;
		indirect_col = min(indirect_col, direct_col);
		indirect_col = mix(indirect_col, direct_col, border_ramp * _ShadowBorderColor.rgb);
		contribution = mix(indirect_col, direct_col, strength_ramp);
	} else {
		if (LIGHT_IS_DIRECTIONAL) {
			// lilToon's non-shadow path applies light color without an
			// NdotL ramp. This keeps face/eye materials bright under the
			// default VRChat-style backlit scene.
			contribution = ALBEDO;
			float receive_shadow = mix(1.0, clamp(ATTENUATION, 0.0, 1.0), lt_shadow_receive());
			contribution *= receive_shadow;
			shadow_mix = receive_shadow;
		} else {
			// Keep local/additional lights shape-aware.
			float half_lambert = lt_half_lambert(N, L);
			contribution = ALBEDO * half_lambert;
			shadow_mix = half_lambert;
		}
	}

	vec3 V = normalize(VIEW);
	vec3 feature_light = lt_matcap_light(N, V, ALBEDO, light_color, shadow_mix, UV);
	feature_light += lt_backlight(N, L, V, ALBEDO, light_color, UV, ATTENUATION);
	feature_light += lt_rim_light(N, V, ALBEDO, light_color, shadow_mix, UV);

	float light_atten = LIGHT_IS_DIRECTIONAL ? 1.0 : ATTENUATION;
	// lilToon composes the base/shadow color before light multiplication.
	// Godot multiplies DIFFUSE_LIGHT by ALBEDO after light(), which would
	// apply the base texture twice here, so route the composed contribution
	// through SPECULAR_LIGHT alongside the additive feature terms.
	SPECULAR_LIGHT += (contribution * light_color + feature_light) * light_atten;
}
