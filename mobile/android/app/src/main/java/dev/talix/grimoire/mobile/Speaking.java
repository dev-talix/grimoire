package dev.talix.grimoire.mobile;

import android.content.Context;
import android.media.AudioAttributes;
import android.os.Handler;
import android.os.Looper;
import android.speech.tts.TextToSpeech;
import android.speech.tts.UtteranceProgressListener;

import java.util.List;
import java.util.Locale;

/** Text to speech. Public methods run on the main thread. */
final class Speaking extends UtteranceProgressListener implements TextToSpeech.OnInitListener {
    private static final String UNAVAILABLE = "Text to speech isn't available on this phone.";

    private final Handler main = new Handler(Looper.getMainLooper());
    private final TextToSpeech tts;
    private boolean ready;
    private boolean closed;
    private String broken;
    // Text waiting for the engine to start, and the reply for it.
    private String queuedText;
    private Reply current;
    private String lastUtterance;
    private int jobs;

    Speaking(Context context) {
        tts = new TextToSpeech(context.getApplicationContext(), this);
    }

    boolean failed() {
        return broken != null;
    }

    void speak(String text, Reply reply) {
        silence();
        current = reply;
        if (ready) start(text);
        else queuedText = text;
    }

    /** Stops playback. A pending speak resolves, since stopping was asked for. */
    void silence() {
        queuedText = null;
        if (ready) tts.stop();
        finish(null);
    }

    void shutdown() {
        silence();
        closed = true;
        tts.shutdown();
    }

    @Override
    public void onInit(int status) {
        main.post(() -> {
            if (closed) return;
            if (status != TextToSpeech.SUCCESS) {
                broken = UNAVAILABLE;
            } else if (tts.setLanguage(Locale.getDefault()) < 0) {
                broken = "Text to speech has no voice for your phone's language. Add one in Settings, Text-to-speech.";
            } else if (tts.getVoice() == null || tts.getVoice().isNetworkConnectionRequired()) {
                broken = "Select an offline voice in your text-to-speech settings to hear replies.";
            } else {
                ready = true;
                tts.setOnUtteranceProgressListener(this);
                tts.setAudioAttributes(new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_ASSISTANT)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build());
            }
            String text = queuedText;
            queuedText = null;
            if (broken != null) finish(broken);
            else if (text != null) start(text);
        });
    }

    private void start(String text) {
        List<String> parts = Rules.chunks(text, TextToSpeech.getMaxSpeechInputLength());
        if (parts.isEmpty()) {
            finish(null);
            return;
        }
        String job = "say-" + (++jobs) + "-";
        for (int i = 0; i < parts.size(); i++) {
            lastUtterance = job + i;
            if (tts.speak(parts.get(i), TextToSpeech.QUEUE_ADD, null, lastUtterance) != TextToSpeech.SUCCESS) {
                tts.stop();
                broken = "Couldn't start speaking.";
                finish(broken);
                return;
            }
        }
    }

    private void finish(String error) {
        Reply reply = current;
        current = null;
        lastUtterance = null;
        if (reply == null) return;
        if (error == null) reply.ok("null");
        else reply.fail(error);
    }

    /** Whether it's part of the text being read now. */
    private boolean speaking(String utteranceId) {
        return lastUtterance != null && utteranceId.startsWith(lastUtterance.substring(0, lastUtterance.lastIndexOf('-') + 1));
    }

    @Override
    public void onStart(String utteranceId) {
        main.post(() -> {
            if (!closed && current != null && speaking(utteranceId)) current.started();
        });
    }

    @Override
    public void onDone(String utteranceId) {
        main.post(() -> {
            if (!closed && utteranceId.equals(lastUtterance)) finish(null);
        });
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onError(String utteranceId) {
        main.post(() -> {
            if (!closed && speaking(utteranceId)) {
                tts.stop();
                broken = "Speaking failed.";
                finish(broken);
            }
        });
    }
}
