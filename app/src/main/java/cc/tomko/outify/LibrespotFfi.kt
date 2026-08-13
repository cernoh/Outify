package cc.tomko.outify

import android.content.Context

object LibrespotFfi {

    @JvmStatic
    external fun libInit(
        context: Context,
        clientId: String = "819a62c83de24821b2654387bc84f136",
        clientSecret: String = "6db424c706d34cf7810a5c8c59324182"
    )

    @JvmStatic
    external fun updateClientCredentials(clientId: String, clientSecret: String)

    @JvmStatic
    external fun setAudioCacheSizeLimit(bytes: Long)

    /**
     * Enables/disables the native offline-cache policy. While active it
     * prevents the network fallback for tracks that were already played and
     * are missing from the offline audio cache. It only takes effect when all
     * required materials (cached credentials + audio cache) are available.
     * It does NOT enable playback without a network session.
     */
    @JvmStatic
    external fun setOfflineCachePolicy(enabled: Boolean)

    /** True when the offline-cache policy is enabled AND all required materials are available. */
    @JvmStatic
    external fun isOfflineCachePolicyActive(): Boolean

    /**
     * True when the given track URI is present in the offline audio cache.
     * Only verifiable for single playable tracks seen this session; false
     * must not be treated as a guarantee.
     */
    @JvmStatic
    external fun isTrackCached(trackUri: String): Boolean

    /** JSON status of the offline cache for the settings UI. */
    @JvmStatic
    external fun getOfflineCacheStatus(): String
}