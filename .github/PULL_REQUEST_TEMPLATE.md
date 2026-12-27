## Summary
Briefly describe what this PR changes and why.

## Verification Checklist
- [ ] `bash check-arch.sh` passes (zero chip leakage, HAL v1 ABI, pure English kernel, zero secrets)
- [ ] Relevant board QEMU / hardware tests pass (`test-virt.sh`, `test-arm-cm3.sh`, `test-sifive-u.sh`, `test.sh`)
- [ ] If touching `tools/moly-studio/`, verified `python3 -m py_compile tools/moly-studio/server.py`
- [ ] Documentation updated (`docs/` or `README.md`) if user-facing behavior changed
