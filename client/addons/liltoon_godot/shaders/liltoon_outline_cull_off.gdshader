// liltoon_outline_cull_off.gdshader
//
// Outline next_pass for cull-off source materials. Sana's lilToon materials
// still use _OutlineCull=Front, so this currently keeps the same cull-front
// render mode while preserving a separate variant path for future cull policy.

shader_type spatial;
render_mode cull_front, ambient_light_disabled, specular_disabled, alpha_to_coverage_and_one;

#if 0
// Doc-only declarations for Godot's inspector. Real uniforms live in
// liltoon_outline_common.gdshaderinc, but Godot extracts /** */ shader-parameter
// help from the top-level .gdshader source.
/** Outline color. */
uniform float _OutlineColor;
/** Outline texture. */
uniform float _OutlineTex;
/** Outline width in lilToon units. */
uniform float _OutlineWidth;
/** Texture mask controlling outline width. */
uniform float _OutlineWidthMask;
/** Enables light-dependent outline color variation. */
uniform float _OutlineEnableLighting;
/** Color used for light-dependent outline tinting. */
uniform float _OutlineLitColor;
/** Multiplies the lit outline tint by the outline texture. */
uniform float _OutlineLitApplyTex;
/** Scale applied to light-dependent outline tinting. */
uniform float _OutlineLitScale;
/** Offset applied to light-dependent outline tinting. */
uniform float _OutlineLitOffset;
/** Lets cast-shadow attenuation darken lit outline tint. */
uniform float _OutlineLitShadowReceive;
/** Alpha-test threshold for outline clipping. */
uniform float _Cutoff;
/** How the alpha mask combines with outline texture alpha. */
uniform float _AlphaMaskMode;
/** Alpha mask texture. */
uniform float _AlphaMask;
/** Unity texture transform for the alpha mask: X/Y tiling, Z/W offset. */
uniform float _AlphaMask_ST;
/** Alpha mask scale used by lilToon alpha mask modes. */
uniform float _AlphaMaskScale;
/** Alpha mask offset/value used by lilToon alpha mask modes. */
uniform float _AlphaMaskValue;
/** Enables alpha-to-coverage for outline clipping. */
uniform float _OutlineAlphaToMask;
/** Amount of distance compensation applied to outline width. */
uniform float _OutlineFixWidth;
/** Chooses whether vertex color channels mask outline width. */
uniform float _OutlineVertexR2Width;
/** Small view-direction offset to reduce z-fighting with the base pass. */
uniform float _OutlineZBias;
/** Godot-specific alpha-to-coverage smoothing edge for outline passes. */
uniform float _GodotOutlineAlphaAntialiasingEdge;
#endif
#include "res://addons/liltoon_godot/shaders/liltoon_outline_common.gdshaderinc"
