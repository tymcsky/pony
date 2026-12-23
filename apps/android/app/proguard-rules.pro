# The native library calls these by their names.
-keep class dev.pony.app.Native { *; }
-keep class * implements dev.pony.app.Native$Listener { *; }
-keep interface dev.pony.app.Native$Listener { *; }
