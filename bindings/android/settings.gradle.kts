pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        maven { url = uri("../../target/build/android-aar/local-maven") }
        google()
        mavenCentral()
    }
}

rootProject.name = "sc-content-android-preview"
