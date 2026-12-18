"""Exercise the installed helper's fixed paths in a disposable filesystem."""
from pathlib import Path
import subprocess
import tempfile


def check(root):
    assets = Path(__file__).resolve().parents[3] / "data/login"
    # Substitute paths only in a test copy. The privileged helper accepts
    # neither an alternate root nor an environment-supplied command.
    script = (assets / "glaze-login-theme").read_text()
    script = script.replace("/usr/share/glaze/login", str(assets))
    for prefix in ("/etc/", "/usr/share/sddm/"):
        script = script.replace(prefix, str(root) + prefix)
    helper = root / "test-helper"
    helper.write_text(script)
    theme = root / "usr/share/sddm/themes/Clay/metadata.desktop"
    theme.parent.mkdir(parents=True)
    theme.touch()

    def run(*args, success=True):
        proc = subprocess.run(["/bin/sh", helper, *args], capture_output=True)
        assert (proc.returncode == 0) == success, (args, proc.stderr)

    for backend, path, expected in [
        ("gtk", "xdg/lightdm/lightdm-gtk-greeter.conf.d/90-glaze.conf", "theme-name=GlazeDE"),
        ("slick", "lightdm/slick-greeter.conf", "background.png"),
        ("regreet", "greetd/regreet.toml", "background.png"),
        ("sddm", "sddm.conf.d/99-glaze.conf", "Current=Clay"),
    ]:
        target = root / "etc" / path
        choice = "theme:Clay" if backend == "sddm" else "glaze"
        run(backend, choice)
        assert expected in target.read_text()
        run(backend, "default")
        assert not target.exists()
        target.write_text("administrator config")
        run(backend, choice, success=False)
        run(backend, "default", success=False)
        assert target.read_text() == "administrator config"
        target.unlink()

    run("sddm", "theme:../Clay", success=False)
    run("sddm", "theme:missing", success=False)
    run("unknown", "glaze", success=False)
    run("gdm", "glaze", success=False)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp))
