import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import setup


class SetupTest(unittest.TestCase):
    def test_lifecycle(self):
        with tempfile.TemporaryDirectory(prefix="Rusty ü ") as folder, \
                patch.dict(os.environ, PATH="/usr/bin"):
            home = Path(folder)
            setup.SOURCE = Path("target/setup/payload").resolve()
            profile = home / ".profile"
            profile.write_text("# existing\n")
            binary = home / ".local/bin/kg"
            binary.parent.mkdir(parents=True)
            binary.write_text("existing")
            with self.assertRaises(ValueError):
                setup.change(home)
            self.assertEqual(binary.read_text(), "existing")
            binary.unlink()
            setup.change(home)
            previous = binary.resolve()
            with patch.object(setup, "verify", side_effect=[None, RuntimeError()]):
                with self.assertRaises(RuntimeError):
                    setup.change(home)
            self.assertEqual(binary.resolve(), previous)
            setup.change(home)
            self.assertFalse(previous.exists())
            self.assertEqual(profile.read_text().count(setup.PROFILE), 1)
            binary.unlink()
            binary.write_text("replacement")
            setup.change(home, remove=True)
            self.assertEqual(binary.read_text(), "replacement")
            self.assertEqual(profile.read_text(), "# existing\n")
            self.assertFalse((binary.parent / "rusty").is_symlink())


if __name__ == "__main__":
    unittest.main()
