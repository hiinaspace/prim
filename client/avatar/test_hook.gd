extends RefCounted
## Test and dev switches (PRIM_FAULT=..., PRIM_MOVIE_FAULT, PRIM_AVATAR_LOSS, PRIM_AVATAR_REMOTE=same). They are read
## only through here. Two gates, both must say "debug":
##  - the engine: OS.is_debug_build(). The shipped engine is a template_release build, where it is false (the
##    editor build the package used to carry made it true for every user, so it could not gate anything);
##  - the native library: PrimRt.is_debug_build() is `cfg!(debug_assertions)` of libprim_native, false in every
##    `--release` package build.
## Either one off, or no native library (or one without the function), means the hooks are off. Tests and prim-try
## run an editor or debug engine with the debug native library, so they keep the hooks.

static var _native_debug := -1 # cached: the native library cannot change under a running engine


## True when the engine is a debug/editor build and the native library says it is a debug-assertions build.
static func native_debug() -> bool:
	if _native_debug < 0:
		_native_debug = 1 if (OS.is_debug_build() and _native_says_debug()) else 0
	return _native_debug == 1


static func _native_says_debug() -> bool:
	if not ClassDB.class_exists("PrimRt"):
		return false
	var o: Object = ClassDB.instantiate("PrimRt")
	if o == null or not o.has_method("is_debug_build"):
		return false
	var d: bool = o.call("is_debug_build") == true
	if not (o is RefCounted):
		o.free()
	return d


## The value of environment variable `name`, or "" when switches are off. `debug` is injectable for tests.
static func get_hook(name: String, debug: bool = native_debug()) -> String:
	return OS.get_environment(name) if debug else ""
