# The title's own lighting: ray tracing on the Mac GPU's ray-tracing hardware. Not run by itself: play-main-mac.sh
# reads it first, on the native Metal backend (WINMAC_GPU=metal, as repro-native.sh and play-logged.sh start it),
# unless RAYS=0.
# It uses play-main-mac.sh's d() and arguments. Any switch set before the launcher wins. Series S profile: the fourteen
# programs named below are the tracing programs that profile runs.
d WINMAC_METAL_RT only
d WINMAC_METAL_RT_FREE 1
d WINMAC_METAL_RT_REFIT 1
d WINMAC_METAL_RT_COPY 1
d WINMAC_METAL_RT_COMPACT 1
d WINMAC_METAL_RT_ORDERED 1
d WINMAC_METAL_RT_POSITIONS_MB 256
# Series X profile (WINMAC_CONSOLE=series-x): the title may run tracing programs the Series S profile does not, and
# with the console builder not called (only) a program left as translated would walk structures that are not there.
# So every program with a tracing replacement (each .compute.views file in shaders/replace, the fourteen below among
# them) is replaced.
case "${WINMAC_CONSOLE:-} $*" in
  *series-x*)
    all=$(ls "$(dirname "$0")/../../shaders/replace/"*.compute.views 2>/dev/null | sed 's|.*/||; s|\..*||' | paste -sd, -)
    [ -n "$all" ] && d WINMAC_SHADER_REPLACE "$all" ;;
esac
d WINMAC_SHADER_REPLACE f607780aa8e502d0,36f04a4ed0ad1d9b,f22a76fcb967ee59,b58eb3ca6ee46427,3592426e3e9142d8,32ed072b9f845048,0873f80dd84a3c5c,559d9f0184e15fe3,a1b20bc47e3c9597,e8c962358d862e3f,17829ac71aab4e8d,afeea48bbb9913ad,caf96a3229145fa6,6d7fe7745ab9c6d8
# With the console builder not called, tracing counts as held back, so the launcher's WINMAC_RAY_SKIP (default
# activate,shadow) would leave out the screen probes' ray choice (CS_ScreenProbes_ActivateRays) in every frame; 0 runs
# it. And the two stand-ins for rays that never hit are off: WINMAC_AMBIENT (the even fill light that lit everything
# around a lamp) and WINMAC_ALPHA_LIGHT (cleared the fog and glass light volume, made for missed rays indoors; not
# checked indoors with rays). WINMAC_AMBIENT=estimate WINMAC_ALPHA_LIGHT=0 put the launcher's back.
# With rays that hit, global_illumination_quality = low in settings.ini (the F10 menu's "Global illumination quality")
# makes light and shadow edges pop from frame to frame; the title's own medium is steady, for about 6 fps at the same
# render size, which the upscaler at balanced (0.58 of the output a side, 1120x624 for 1920x1080) mostly wins back.
# Both win over settings.ini; set either to your own value, or empty to leave the file's.
d WINMAC_GI_QUALITY medium
d WINMAC_UPSCALER_MODE balanced
d WINMAC_RAY_SKIP 0
d WINMAC_AMBIENT ''
d WINMAC_ALPHA_LIGHT ''
# RAYS_PLUS=1 adds the nineteen shader replacements that do not trace (water, decals and others: they load and run;
# whether the picture is better with them is not yet checked).
if [ "${RAYS_PLUS:-}" = 1 ]; then
    WINMAC_SHADER_REPLACE="$WINMAC_SHADER_REPLACE,1aa247ed3653b616,07fb4c723c4241ed,d72397c79be4bd1a,d3c330847c597f3c,ecbdc68c0c21db6f,926c46bab3b86bd6,6871d6e4b3ac9a10,b96880482a17f632,1f1fbd86759b3da2,c4183d3cbee28e8e,e4a9f58e3acfcf7b,2561af9577c47289,191ecaed66eea3b1,a1bf269d5b19f025,b8f3f7979d6bbc50,136986812880cead,7c649c422f6208e4,c3f65a5eb6b8cbb3,7c1419b5888b6d38"
    export WINMAC_SHADER_REPLACE
fi
