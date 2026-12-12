import javax.inject.Inject

plugins {
    id("com.android.application")
}

// Push notifications are opt-in: drop your own Firebase config at app/google-services.json.
if (file("google-services.json").exists()) {
    apply(plugin = "com.google.gms.google-services")
}

android {
    namespace = "dev.talix.grimoire.mobile"
    compileSdk = 36

    defaultConfig {
        applicationId = "dev.talix.grimoire.mobile"
        minSdk = 26
        targetSdk = 36
        versionCode = 2
        versionName = "0.5.1"
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    constraints {
        // Play services pulls Fragment 1.1, which predates the activity result API.
        implementation("androidx.fragment:fragment:1.8.9")
    }
    implementation("androidx.activity:activity:1.12.4")
    implementation("androidx.core:core:1.18.0")
    implementation("androidx.webkit:webkit:1.18.0")
    implementation("com.google.android.gms:play-services-code-scanner:16.1.0")
    implementation("com.google.firebase:firebase-messaging:26.0.3")
    testImplementation("junit:junit:4.13.2")
}

/** Copies the built phone page from mobile/www into the app's assets under www/. */
abstract class BundlePhonePage : DefaultTask() {
    @get:Internal
    abstract val www: DirectoryProperty

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val files: ConfigurableFileCollection

    @get:OutputDirectory
    abstract val output: DirectoryProperty

    @get:Inject
    abstract val fs: FileSystemOperations

    @TaskAction
    fun bundle() {
        val root = www.get().asFile
        val page = root.resolve("phone.html")
        if (!page.isFile) {
            throw GradleException("Missing $page. Build the phone page into mobile/www first; see mobile/android/README.md.")
        }
        // The app serves www/ under https://appassets.androidplatform.net/www/, so a "/assets/..." path would miss.
        if (Regex("""(?:src|href)\s*=\s*["']/(?!/)""").containsMatchIn(page.readText())) {
            throw GradleException("$page loads files from absolute paths. Build it with relative paths (Vite: base: \"./\").")
        }
        fs.sync {
            from(root) {
                exclude("**/*.map", "**/.*")
            }
            into(output.dir("www"))
        }
    }
}

/** Reuses the repository's app-icon.png as the launcher icon. */
abstract class BundleIcon : DefaultTask() {
    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val icon: RegularFileProperty

    @get:OutputDirectory
    abstract val output: DirectoryProperty

    @get:Inject
    abstract val fs: FileSystemOperations

    @TaskAction
    fun bundle() {
        fs.sync {
            from(icon)
            into(output.dir("mipmap-nodpi"))
            rename { "ic_launcher_art.png" }
        }
    }
}

val wwwDir = layout.projectDirectory.dir("../../www")
val iconFile = layout.projectDirectory.file("../../../app-icon.png")

androidComponents {
    onVariants { variant ->
        val name = variant.name.replaceFirstChar { it.uppercase() }
        val page = tasks.register<BundlePhonePage>("bundle${name}PhonePage") {
            www.set(wwwDir)
            files.from(wwwDir)
        }
        val icon = tasks.register<BundleIcon>("bundle${name}Icon") {
            this.icon.set(iconFile)
        }
        variant.sources.assets?.addGeneratedSourceDirectory(page, BundlePhonePage::output)
        variant.sources.res?.addGeneratedSourceDirectory(icon, BundleIcon::output)
    }
}
