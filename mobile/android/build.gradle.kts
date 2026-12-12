plugins {
    id("com.android.application") version "9.5.3" apply false
    // Applied by app/build.gradle.kts only when app/google-services.json exists.
    id("com.google.gms.google-services") version "4.6.0" apply false
}
