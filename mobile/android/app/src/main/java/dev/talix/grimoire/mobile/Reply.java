package dev.talix.grimoire.mobile;

/** Finishes one bridge call. Exactly one of ok and fail runs, once. */
interface Reply {
    /** Speech can be heard. Only speak uses it, and it may run more than once. */
    void started();

    /** json is the result as JSON text; "null" for actions with no result. */
    void ok(String json);

    void fail(String error);
}
