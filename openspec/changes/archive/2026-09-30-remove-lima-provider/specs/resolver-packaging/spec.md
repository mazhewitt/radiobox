## REMOVED Requirements

### Requirement: Guest login user is in the `audio` group on qemu hosts

**Reason**: Its only mechanism, `deploy/vm/bootstrap_lima_vm.py`, is deleted with the Lima provider (⚑9).
**Migration**: On the Fusion dev VM the SSH login user is added to `audio` by the documented manual step in `deploy/fusion/VM-REQUIREMENTS.md`; containers get `GroupAdd=audio` from the rendered Quadlets when `/dev/snd` exists.
