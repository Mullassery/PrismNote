"""Small Flask app for link previews.

Its notebook routes were never built: they answer 501. To open and run
notebooks, start the PrismNote server with the ``prismnote`` command.
"""

from . import __version__

NOT_BUILT = "Not available here. Start the PrismNote server with the 'prismnote' command."


def create_flask_app():
    """Create Flask app for REST API."""
    try:
        from flask import Flask, jsonify, request
    except ImportError:
        raise ImportError(
            "Flask is required for REST API. Install with: pip install flask"
        ) from None

    app = Flask(__name__)

    @app.route("/health", methods=["GET"])
    def health():
        """Health check."""
        return jsonify({"status": "healthy", "service": "prismnote", "version": __version__})

    @app.route("/notebooks", methods=["GET", "POST"])
    @app.route("/notebooks/<notebook_id>/<action>", methods=["POST"])
    def notebooks(notebook_id=None, action=None):
        """Not built."""
        return jsonify({"status": "error", "message": NOT_BUILT}), 501

    @app.route("/preview", methods=["POST"])
    def link_preview():
        """Return an SSRF-safe link preview for a user-supplied URL.

        The fetch is delegated to MudFish (optional ``prismnote[preview]``
        extra), which blocks private/loopback/link-local targets -- so a
        notebook link card cannot be used to probe localhost or the cloud
        metadata service.
        """
        data = request.get_json() or {}
        url = data.get("url")

        if not url:
            return (
                jsonify({"status": "error", "message": "url required"}),
                400,
            )

        from .link_preview import LinkPreviewError, fetch_link_preview

        try:
            preview = fetch_link_preview(url, render_js=bool(data.get("render_js", False)))
        except LinkPreviewError as exc:
            return jsonify({"status": "error", "message": str(exc)}), 400

        return jsonify({"status": "ok", "preview": preview.to_dict()})

    return app


def run_server(host: str = "127.0.0.1", port: int = 8007):
    """Run the REST API server (defaults to loopback 127.0.0.1)."""
    app = create_flask_app()
    app.run(host=host, port=port, debug=False)


if __name__ == "__main__":
    run_server()
