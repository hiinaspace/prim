extends RefCounted
## Test and dev switches for the avatar code (PRIM_FAULT=no-normalize|bad-eye, PRIM_AVATAR_REMOTE=same).
## They are read only through here. The shipped client runs the Godot EDITOR build, so the engine's own
## OS.is_debug_build() is true for every user and cannot gate anything. The gate is the native library instead:
## PrimRt.is_debug_build() is `cfg!(debug_assertions)` of libprim_native, false in every `--release` package build.
## No native library (or one without the function) means the hooks are off.


## True when the native library says it is a debug-assertions build.
static func native_debug() -> bool:
	if not ClassDB.class_exists("PrimRt"):
		return false
	var o: Object = ClassDB.instantiate("PrimRt")
	if o == null or not o.has_method("is_debug_build"):
		return false
	return o.call("is_debug_build") == true


## The value of environment variable `name`, or "" when switches are off. `debug` is injectable for tests.
static func get_hook(name: String, debug: bool = native_debug()) -> String:
	return OS.get_environment(name) if debug else ""
