// SPDX-License-Identifier: MIT OR Apache-2.0
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.os.Build;
import org.json.JSONArray;
import org.json.JSONObject;

/** Read-only public Android codec capability inventory; does not start decoders. */
public final class CodecProbe {
    public static void main(String[] args) throws Exception {
        JSONObject result = new JSONObject();
        result.put("model", Build.MODEL);
        result.put("androidApi", Build.VERSION.SDK_INT);
        result.put("scope", "Advertised capabilities, not a successful decode or latency measurement");
        JSONArray decoders = new JSONArray();
        String[] types = {"video/av01", "video/hevc", "video/avc"};
        int[][] targets = {{3440,1440,60}, {3840,2160,60}, {2560,1440,60}, {1920,1080,120}};
        for (MediaCodecInfo info : new MediaCodecList(MediaCodecList.ALL_CODECS).getCodecInfos()) {
            if (info.isEncoder()) continue;
            for (String mime : types) {
                boolean present = false;
                for (String supported : info.getSupportedTypes()) {
                    if (mime.equalsIgnoreCase(supported)) present = true;
                }
                if (!present) continue;
                JSONObject entry = new JSONObject();
                entry.put("name", info.getName());
                entry.put("mime", mime);
                entry.put("hardwareAccelerated", info.isHardwareAccelerated());
                entry.put("softwareOnly", info.isSoftwareOnly());
                entry.put("vendor", info.isVendor());
                try {
                    MediaCodecInfo.CodecCapabilities caps = info.getCapabilitiesForType(mime);
                    entry.put("lowLatencyFeature", caps.isFeatureSupported("low-latency"));
                    entry.put("maxInstances", caps.getMaxSupportedInstances());
                    JSONArray profiles = new JSONArray();
                    for (MediaCodecInfo.CodecProfileLevel profile : caps.profileLevels) {
                        JSONObject item = new JSONObject();
                        item.put("profile", profile.profile);
                        item.put("level", profile.level);
                        profiles.put(item);
                    }
                    entry.put("profiles", profiles);
                    MediaCodecInfo.VideoCapabilities video = caps.getVideoCapabilities();
                    if (video != null) {
                        entry.put("supportedWidths", video.getSupportedWidths().toString());
                        entry.put("supportedHeights", video.getSupportedHeights().toString());
                        JSONArray sizes = new JSONArray();
                        for (int[] target : targets) {
                            JSONObject item = new JSONObject();
                            item.put("width", target[0]); item.put("height", target[1]); item.put("fps", target[2]);
                            boolean supported = false;
                            try { supported = video.areSizeAndRateSupported(target[0], target[1], target[2]); }
                            catch (IllegalArgumentException ignored) {}
                            item.put("advertisedSupported", supported);
                            sizes.put(item);
                        }
                        entry.put("targets", sizes);
                    }
                } catch (Exception error) {
                    entry.put("queryError", error.getClass().getSimpleName());
                }
                decoders.put(entry);
            }
        }
        result.put("decoders", decoders);
        System.out.println(result.toString());
    }
}
