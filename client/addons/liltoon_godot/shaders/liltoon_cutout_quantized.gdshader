// liltoon_cutout_quantized.gdshader
//
// Diagnostic-only cutout variant used by the Hiyori color parity capture
// harness. It bypasses Godot's ALPHA_SCISSOR_THRESHOLD/ALPHA_ANTIALIASING_EDGE
// path and writes a Unity-style derivative coverage ramp quantized to an
// explicit MSAA sample ladder.

shader_type spatial;
render_mode depth_prepass_alpha, cull_back, ambient_light_disabled, specular_disabled, alpha_to_coverage_and_one;

#include "res://addons/liltoon_godot/shaders/liltoon_common.gdshaderinc"

uniform float _GodotAlphaCoverageQuantizeSamples : hint_range(1.0, 16.0, 1.0) = 8.0;


float lt_quantized_cutout_coverage(float alpha) {
	float coverage = clamp((alpha - _Cutoff) / max(fwidth(alpha), 0.0001) + 0.5, 0.0, 1.0);
	float samples = max(_GodotAlphaCoverageQuantizeSamples, 1.0);
	return clamp(floor(coverage * samples + 0.5) / samples, 0.0, 1.0);
}


void fragment() {
	lt_front_facing = FRONT_FACING ? 1.0 : 0.0;
	vec4 base = lt_base_color(UV);
	float alpha = lt_apply_alpha_mask(base.a, UV);
	float alpha_to_mask = step(0.5, _AlphaToMask);
	if (alpha_to_mask > 0.5) {
		ALPHA = lt_quantized_cutout_coverage(alpha);
		if (ALPHA <= 0.0) {
			discard;
		}
	} else {
		if (alpha < _Cutoff) {
			discard;
		}
		ALPHA = 1.0;
	}
	vec4 normal_data = lt_normal_map_data(UV);
	if (normal_data.a > 0.5) {
		NORMAL_MAP = normal_data.rgb;
		NORMAL_MAP_DEPTH = 1.0;
	}
	ALBEDO = base.rgb;
	ROUGHNESS = 1.0;
	METALLIC = 0.0;
	SPECULAR = 0.0;
}
