#!/bin/sh
# Builds android/media.jar (nsh.json `android.libraries`) from android/java,
# as build-media.cmd does on Windows: the media session, its notification and
# the playback service, a room and a sync in the background, the folder dialog,
# and the app's own updates.
# Run it after changing the Java; `nsh package` turns the jar into dex.
# Needs JAVA_HOME (or javac on the PATH) and ANDROID_HOME with platforms;android-35.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
platform="${ANDROID_HOME:?set ANDROID_HOME to the Android SDK}/platforms/android-35/android.jar"
bin="${JAVA_HOME:+$JAVA_HOME/bin/}"
classes="$here/build/classes"

rm -rf "$here/build"
mkdir -p "$classes"
find "$here/java" -name '*.java' > "$here/build/sources.txt"
"${bin}javac" --release 11 -Xlint:-options -classpath "$platform" -d "$classes" @"$here/build/sources.txt"
"${bin}jar" --create --file "$here/media.jar" -C "$classes" .
echo "Built $here/media.jar"
