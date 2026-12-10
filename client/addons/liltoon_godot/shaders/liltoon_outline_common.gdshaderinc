// liltoon_outline_common.gdshaderinc
//
// Shared vertex + fragment/light code for the outline next_pass shaders. This
// is still an MVP pass: object-space normal inflation, _OutlineWidthMask
// modulation, alpha/cutout clipping, view-direction Z bias, and lilToon's
// basic outline-lit tint. Full parity (vector texture, tone correction) stays
// deferred.

group_uniforms Outline;
uniform vec4 _OutlineColor : source_color = vec4(0.6, 0.56, 0.73, 1.0);
uniform sampler2D _OutlineTex : source_color, hint_default_white;
uniform float _OutlineWidth : hint_range(0.0, 1.0) = 0.08;
uniform sampler2D _OutlineWidthMask : source_color, hint_default_white;
uniform float _OutlineEnableLighting : hint_range(0.0, 1.0, 1.0) = 1.0;
uniform vec4 _OutlineLitColor : source_color = vec4(1.0, 0.2, 0.0, 0.5);
uniform float _OutlineLitApplyTex : hint_range(0.0, 1.0, 1.0) = 0.0;
uniform float _OutlineLitScale = 10.0;
uniform float _OutlineLitOffset = -8.0;
uniform float _OutlineLitShadowReceive : hint_range(0.0, 1.0, 1.0) = 0.0;

group_uniforms Alpha_Cutout;
uniform float _Cutoff : hint_range(-0.01, 1.0) = 0.5;
uniform float _AlphaMaskMode : hint_range(0.0, 4.0, 1.0) = 0.0;
uniform sampler2D _AlphaMask : source_color, hint_default_white;
uniform vec4 _AlphaMask_ST = vec4(1.0, 1.0, 0.0, 0.0);
uniform float _AlphaMaskScale : hint_range(-1.0, 1.0) = 1.0;
uniform float _AlphaMaskValue : hint_range(-1.0, 1.0) = 0.0;
uniform float _OutlineAlphaToMask : hint_range(0.0, 1.0, 1.0) = 0.0;

uniform float _OutlineFixWidth : hint_range(0.0, 1.0) = 0.5;
uniform float _OutlineVertexR2Width : hint_range(0.0, 2.0, 1.0) = 0.0;
uniform float _OutlineZBias : hint_range(0.0, 0.05) = 0.003;

group_uniforms Godot_Compatibility;
uniform float _GodotOutlineAlphaAntialiasingEdge : hint_range(0.0, 1.0) = 0.3;

group_uniforms;


#include "res://addons/liltoon_godot/shaders/liltoon_space_common.gdshaderinc"


float lt_outline_apply_alpha_mask(float base_alpha, vec2 uv) {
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


void vertex() {
	float width_mask = texture(_OutlineWidthMask, UV).r;
	float width = _OutlineWidth * 0.01 * width_mask;
	if (_OutlineVertexR2Width > 0.5 && _OutlineVertexR2Width < 1.5) {
		width *= COLOR.r;
	} else if (_OutlineVertexR2Width > 1.5) {
		width *= COLOR.a;
	}
	vec3 world_pos = (MODEL_MATRIX * vec4(VERTEX, 1.0)).xyz;
	float distance_fix = mix(1.0, clamp(length(CAMERA_POSITION_WORLD - world_pos), 0.0, 1.0), clamp(_OutlineFixWidth, 0.0, 1.0));
	width *= distance_fix;
	VERTEX += normalize(NORMAL) * width;
	vec3 camera_pos_object = (inverse(MODEL_MATRIX) * vec4(CAMERA_POSITION_WORLD, 1.0)).xyz;
	vec3 view_dir_object = normalize(camera_pos_object - VERTEX);
	VERTEX -= view_dir_object * _OutlineZBias;
}


void fragment() {
	vec4 outline_tex = texture(_OutlineTex, UV);
	float alpha = lt_outline_apply_alpha_mask(outline_tex.a, UV);
	if (alpha < _Cutoff) {
		discard;
	}
	float alpha_to_mask = step(0.5, _OutlineAlphaToMask);
	ALPHA = mix(1.0, alpha, alpha_to_mask);
	ALPHA_SCISSOR_THRESHOLD = _Cutoff * alpha_to_mask;
	ALPHA_ANTIALIASING_EDGE = _GodotOutlineAlphaAntialiasingEdge * alpha_to_mask;
	vec2 alpha_tex_size = _AlphaMaskMode >= 0.5 ? vec2(textureSize(_AlphaMask, 0)) : vec2(textureSize(_OutlineTex, 0));
	ALPHA_TEXTURE_COORDINATE = UV * max(alpha_tex_size, vec2(1.0));
	// The composed outline color is routed through SPECULAR_LIGHT to avoid
	// Godot's post-light DIFFUSE_LIGHT * ALBEDO multiply.
	ALBEDO = vec3(1.0);
	ROUGHNESS = 1.0;
	METALLIC = 0.0;
	SPECULAR = 0.0;
}


void light() {
	vec3 outline_tex_rgb = texture(_OutlineTex, UV).rgb;
	vec3 base = outline_tex_rgb * _OutlineColor.rgb;
	vec3 outline_color = base;
	if (_OutlineEnableLighting >= 0.5) {
		vec2 outline_normal_vs = lt_outline_lit_normal_2d_view(NORMAL);
		float outline_ndot_l = dot(lt_safe_normalize_2d(outline_normal_vs), lt_safe_normalize_2d(LIGHT.xy)) * 0.5 + 0.5;
		vec3 lit_color = _OutlineLitApplyTex > 0.5 ? outline_tex_rgb * _OutlineLitColor.rgb : _OutlineLitColor.rgb;
		float lit_factor = clamp(outline_ndot_l * _OutlineLitScale + _OutlineLitOffset, 0.0, 1.0) * _OutlineLitColor.a;
		if (_OutlineLitShadowReceive > 0.5) {
			lit_factor *= clamp(ATTENUATION, 0.0, 1.0);
		}
		outline_color = mix(base, lit_color, lit_factor);
	}
	SPECULAR_LIGHT += outline_color;
}
