package dev.talix.grimoire.mobile;

import android.Manifest;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.speech.RecognitionListener;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;

import java.util.ArrayList;

/** Speech to text with the phone's own recognizer. Runs on the main thread. */
final class Listening implements RecognitionListener {
    private final Context context;
    private final Permissions permissions;
    private Reply pending;
    private SpeechRecognizer recognizer;
    private boolean continuous;

    Listening(Context context, Permissions permissions) {
        this.context = context;
        this.permissions = permissions;
    }

    /** With {@code continuous}, for a call, hearing nothing resolves with an empty transcript. */
    void listen(boolean continuous, Reply reply) {
        if (pending != null) {
            reply.fail("Already listening.");
            return;
        }
        if (Build.VERSION.SDK_INT < 31 || !SpeechRecognizer.isOnDeviceRecognitionAvailable(context)) {
            reply.fail("On-device dictation is unavailable. Type a message or install an offline speech language.");
            return;
        }
        pending = reply;
        this.continuous = continuous;
        permissions.request(Manifest.permission.RECORD_AUDIO, granted -> {
            if (pending != reply) return;
            if (!granted) {
                end(null, "Grimoire needs the microphone to listen. Allow it in Settings, Apps, Grimoire, Permissions.");
                return;
            }
            try {
                recognizer = SpeechRecognizer.createOnDeviceSpeechRecognizer(context);
            } catch (UnsupportedOperationException | SecurityException e) {
                end(null, "Couldn't start on-device dictation. Check your speech and microphone settings.");
                return;
            }
            recognizer.setRecognitionListener(this);
            Intent intent = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                    .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                    .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, false)
                    .putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
                    .putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
                    .putExtra(RecognizerIntent.EXTRA_CALLING_PACKAGE, context.getPackageName());
            recognizer.startListening(intent);
        });
    }

    /** Stops recording; the pending listen resolves with what was heard. */
    void finish() {
        if (pending == null) return;
        if (recognizer == null) end(null, "Listening stopped before it started.");
        else recognizer.stopListening();
    }

    /** Discards the recording; the pending listen fails. */
    void cancel(String why) {
        if (pending != null) end(null, why);
    }

    private void end(String transcript, String error) {
        Reply reply = pending;
        pending = null;
        if (recognizer != null) {
            recognizer.cancel();
            recognizer.destroy();
            recognizer = null;
        }
        if (reply == null) return;
        if (error != null) reply.fail(error);
        else reply.ok(Rules.jsString(transcript));
    }

    @Override
    public void onResults(Bundle results) {
        ArrayList<String> heard = results == null ? null : results.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
        end(heard == null || heard.isEmpty() ? "" : heard.get(0), null);
    }

    @Override
    public void onError(int code) {
        boolean silence = code == SpeechRecognizer.ERROR_NO_MATCH || code == SpeechRecognizer.ERROR_SPEECH_TIMEOUT;
        if (continuous && silence) end("", null);
        else end(null, describe(code));
    }

    static String describe(int code) {
        switch (code) {
            case SpeechRecognizer.ERROR_NO_MATCH:
            case SpeechRecognizer.ERROR_SPEECH_TIMEOUT:
                return "Didn't hear anything. Try again.";
            case SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS:
                return "Grimoire needs the microphone to listen. Allow it in Settings, Apps, Grimoire, Permissions.";
            case SpeechRecognizer.ERROR_NETWORK:
            case SpeechRecognizer.ERROR_NETWORK_TIMEOUT:
                return "Check that an offline speech language is installed on this phone.";
            case SpeechRecognizer.ERROR_RECOGNIZER_BUSY:
                return "The phone's speech recognizer is busy. Try again in a moment.";
            case SpeechRecognizer.ERROR_AUDIO:
                return "Couldn't record audio. Another app may be using the microphone.";
            case 12: // ERROR_LANGUAGE_NOT_SUPPORTED, API 31
                return "Speech recognition doesn't support your phone's language yet.";
            case 13: // ERROR_LANGUAGE_UNAVAILABLE, API 31
                return "Download offline speech for your language in Android settings, then try again.";
            default:
                return "Speech recognition failed (error " + code + ").";
        }
    }

    @Override public void onReadyForSpeech(Bundle params) {}
    @Override public void onBeginningOfSpeech() {}
    @Override public void onRmsChanged(float rmsdB) {}
    @Override public void onBufferReceived(byte[] buffer) {}
    @Override public void onEndOfSpeech() {}
    @Override public void onPartialResults(Bundle partialResults) {}
    @Override public void onEvent(int eventType, Bundle params) {}
}
