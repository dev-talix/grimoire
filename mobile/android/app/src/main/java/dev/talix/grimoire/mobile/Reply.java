package dev.talix.grimoire.mobile;

/** Finishes one bridge call. Exactly one of these runs, once. */
interface Reply {
    /** json is the result as JSON text; "null" for actions with no result. */
    void ok(String json);

    void fail(String error);
}
