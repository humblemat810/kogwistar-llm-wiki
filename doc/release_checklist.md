# Release Checklist

## Pre-Release Protocol

Before tagging any release, the version bump must align with the release tag name.

### Steps

1. **Update version in pyproject.toml**
   ```bash
   # Edit version = "X.Y.Z" in pyproject.toml
   ```

2. **Verify alignment before tagging**
   ```bash
   python scripts/verify_release_version.py --tag vX.Y.Z
   # Output: release tag vX.Y.Z matches package version X.Y.Z
   ```
   - If mismatch, either fix the version in pyproject.toml OR use `v<actual>`
   - Do NOT skip this step

3. **Write release notes**
   - Create `doc/release_0.X.Y.md` before tagging
   - Include CI-verified changes, not just code diffs

4. **Commit atomic unit**
   ```bash
   git add pyproject.toml doc/release_0.X.Y.md
   git commit -m "chore: version 0.X.Y + release notes"
   ```

5. **Tag and push**
   ```bash
   git tag v0.X.Y
   git push origin v0.X.Y
   ```

6. **Watch CI**
   - GitHub Actions runs `verify_release_version.py --tag v0.X.Y`
   - All steps must pass before proceeding

### Automation

- Pre-commit hook: `pre-commit install`
  - Runs `verify_release_version.py` on pyproject.toml changes

- Pre-tag hook: (manual verification recommended)
  - Run verification script before creating any release tag

### Common Mistakes to Avoid

- Forgetting to commit the version bump
- Writing release docs but not bumping version
- Using `git tag v0.7.4` when pyproject.toml says `0.7.5`
- Declaring "done" without running the verification script

### Quick Reference

```bash
# Safe release flow
vim pyproject.toml  # set version = "0.7.6"
python scripts/verify_release_version.py --tag v0.7.6
git add pyproject.toml doc/release_0.7.6.md src/kogwistar_llm_wiki/__init__.py
git commit -m "chore: version 0.7.6"
git tag v0.7.6
git push origin --tags
```

