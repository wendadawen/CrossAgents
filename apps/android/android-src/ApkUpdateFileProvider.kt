package dev.crossagents.android

import androidx.core.content.FileProvider

/**
 * Dedicated FileProvider for downloaded update APKs so its authority never
 * collides with Tauri's own FileProvider declaration.
 */
class ApkUpdateFileProvider : FileProvider()
