// SPDX-License-Identifier: GPL-2.0-only OR MIT
// A binfmt_misc handler (Linux 7.3+, CONFIG_BINFMT_MISC_BPF) that runs ELF
// executables whose PT_INTERP starts with "$ORIGIN/" with the loader at that
// path relative to the executable's own directory, as ld.so treats $ORIGIN in
// RUNPATH. Setuid and setgid executables never match. File capabilities are not
// checked: the 7.3 kfuncs read only user.* and security.bpf.* extended attributes,
// not security.capability, so these binaries must never be given capabilities.
#include <linux/types.h>
#include <linux/bpf.h>
#include <bpf/bpf_helpers.h>
#include <bpf/bpf_tracing.h>
#include <bpf/bpf_core_read.h>

#define PATH_LEN 4096
#define INTERP_LEN 256
#define ORIGIN "$ORIGIN/"
#define ORIGIN_LEN 8
#define PT_INTERP 3
#define MAX_PHDRS 64
#define S_ISUID 04000
#define S_ISGID 02000
#define ENOEXEC 8
#define ENAMETOOLONG 36

typedef _Bool bool;

struct path {
	void *mnt;
	void *dentry;
} __attribute__((preserve_access_index));

struct inode {
	unsigned short i_mode;
} __attribute__((preserve_access_index));

struct file {
	struct path f_path;
	struct inode *f_inode;
} __attribute__((preserve_access_index));

struct linux_binprm {
	struct file *file;
} __attribute__((preserve_access_index));

struct binfmt_misc_ops {
	bool (*match)(struct linux_binprm *bprm);
	int (*load)(struct linux_binprm *bprm);
	char name[16];
};

enum bpf_binprm_flags {
	BPF_BINPRM_LOADER = 16,
};

extern int bpf_binprm_set_interp(struct linux_binprm *bprm, const char *path, unsigned long path__sz) __ksym;
extern int bpf_binprm_set_flags(struct linux_binprm *bprm, enum bpf_binprm_flags flags) __ksym;
extern int bpf_path_d_path(const struct path *path, char *buf, unsigned long buf__sz) __ksym;
extern int bpf_dynptr_from_file(struct file *file, __u32 flags, struct bpf_dynptr *ptr__uninit) __ksym;
extern int bpf_dynptr_file_discard(struct bpf_dynptr *dynptr) __ksym;

struct elf64_ehdr {
	unsigned char e_ident[16];
	__u16 e_type, e_machine;
	__u32 e_version;
	__u64 e_entry, e_phoff, e_shoff;
	__u32 e_flags;
	__u16 e_ehsize, e_phentsize, e_phnum, e_shentsize, e_shnum, e_shstrndx;
};

struct elf64_phdr {
	__u32 p_type, p_flags;
	__u64 p_offset, p_vaddr, p_paddr, p_filesz, p_memsz, p_align;
};

// Per-thread scratch: a sleepable program can be preempted, so a per-CPU buffer could be
// rewritten by another exec on the same CPU between building a path and handing it over.
struct scratch {
	char interp[INTERP_LEN];
	char path[2 * PATH_LEN];
};

struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(max_entries, 1);
	__type(key, __u32);
	__type(value, struct scratch);
} blank SEC(".maps");

struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 4096);
	__uint(map_flags, BPF_F_NO_PREALLOC);
	__type(key, __u64);
	__type(value, struct scratch);
} per_thread SEC(".maps");

struct interp {
	__u64 offset;
	__u64 size;
};

// Finds PT_INTERP and checks that it starts with "$ORIGIN/", reading only into the stack.
static bool origin_interp(struct file *file, struct interp *found)
{
	struct bpf_dynptr ptr;
	struct elf64_ehdr ehdr;
	struct elf64_phdr phdr;
	char prefix[ORIGIN_LEN];
	bool ok = 0;

	if (bpf_dynptr_from_file(file, 0, &ptr))
		goto out;
	if (bpf_dynptr_read(&ehdr, sizeof(ehdr), &ptr, 0, 0))
		goto out;
	if (ehdr.e_ident[0] != 0x7f || ehdr.e_ident[1] != 'E' || ehdr.e_ident[2] != 'L' ||
	    ehdr.e_ident[3] != 'F' || ehdr.e_ident[4] != 2 || ehdr.e_phentsize != sizeof(phdr))
		goto out;
	for (int i = 0; i < MAX_PHDRS; i++) {
		if (i >= ehdr.e_phnum)
			break;
		if (bpf_dynptr_read(&phdr, sizeof(phdr), &ptr, ehdr.e_phoff + i * sizeof(phdr), 0))
			break;
		if (phdr.p_type != PT_INTERP)
			continue;
		if (phdr.p_filesz <= ORIGIN_LEN + 1 || phdr.p_filesz > INTERP_LEN)
			break;
		if (bpf_dynptr_read(prefix, ORIGIN_LEN, &ptr, phdr.p_offset, 0))
			break;
		ok = !bpf_strncmp(prefix, ORIGIN_LEN, ORIGIN);
		found->offset = phdr.p_offset;
		found->size = phdr.p_filesz;
		break;
	}
out:
	bpf_dynptr_file_discard(&ptr);
	return ok;
}

// Reads the whole PT_INTERP found by origin_interp; returns its length without the NUL.
static int read_interp(struct file *file, const struct interp *found, char *interp)
{
	struct bpf_dynptr ptr;
	__u64 size = found->size;
	int len = -ENOEXEC;

	if (size <= ORIGIN_LEN + 1 || size > INTERP_LEN)
		return len;
	if (bpf_dynptr_from_file(file, 0, &ptr))
		goto out;
	if (bpf_dynptr_read(interp, size, &ptr, found->offset, 0))
		goto out;
	if (interp[(size - 1) & (INTERP_LEN - 1)] != '\0')
		goto out;
	if (bpf_strncmp(interp, ORIGIN_LEN, ORIGIN))
		goto out;
	len = size - 1;
out:
	bpf_dynptr_file_discard(&ptr);
	return len;
}

static bool privileged(struct file *file)
{
	return BPF_CORE_READ(file, f_inode, i_mode) & (S_ISUID | S_ISGID);
}

static struct scratch *scratch(__u64 *key)
{
	__u32 zero = 0;
	struct scratch *template = bpf_map_lookup_elem(&blank, &zero);

	*key = bpf_get_current_pid_tgid();
	if (!template || bpf_map_update_elem(&per_thread, key, template, BPF_ANY))
		return 0;
	return bpf_map_lookup_elem(&per_thread, key);
}

SEC("struct_ops.s/match")
bool BPF_PROG(origin_match, struct linux_binprm *bprm)
{
	struct file *file = bprm->file;
	struct interp found;

	return file && !privileged(file) && origin_interp(file, &found);
}

struct walk {
	__u64 key;
	int len;
	int slash;
};

static long find_slash(__u64 i, struct walk *walk)
{
	struct scratch *s = bpf_map_lookup_elem(&per_thread, &walk->key);

	if (!s || i >= (__u64)walk->len)
		return 1;
	if (s->path[i & (PATH_LEN - 1)] == '/')
		walk->slash = i;
	return 0;
}

// Keeps the executable's directory with its trailing slash, then appends what follows $ORIGIN/.
static long append(__u64 i, struct walk *walk)
{
	struct scratch *s = bpf_map_lookup_elem(&per_thread, &walk->key);
	char c;

	if (!s || walk->slash < 0 || walk->slash >= PATH_LEN)
		return 1;
	c = s->interp[(ORIGIN_LEN + i) & (INTERP_LEN - 1)];
	s->path[(walk->slash + 1 + i) & (2 * PATH_LEN - 1)] = c;
	return c == '\0';
}

SEC("struct_ops.s/load")
int BPF_PROG(origin_load, struct linux_binprm *bprm)
{
	struct file *file = bprm->file;
	struct walk walk = { .slash = -1 };
	struct interp found;
	struct scratch *s;
	int err = -ENOEXEC;

	if (!file || privileged(file) || !origin_interp(file, &found))
		return -ENOEXEC;
	s = scratch(&walk.key);
	if (!s)
		return -ENOEXEC;
	if (read_interp(file, &found, s->interp) <= ORIGIN_LEN)
		goto out;
	// The executable's real path: symlinks to it resolve to the directory it lives in.
	walk.len = bpf_path_d_path(&file->f_path, s->path, PATH_LEN);
	if (walk.len <= 1 || s->path[0] != '/') {
		err = -ENAMETOOLONG;
		goto out;
	}
	bpf_loop(PATH_LEN, find_slash, &walk, 0);
	if (walk.slash < 0)
		goto out;
	bpf_loop(INTERP_LEN - ORIGIN_LEN, append, &walk, 0);
	s = bpf_map_lookup_elem(&per_thread, &walk.key);
	if (!s)
		goto out;
	s->path[2 * PATH_LEN - 1] = '\0';
	err = bpf_binprm_set_interp(bprm, s->path, sizeof(s->path));
	if (!err)
		err = bpf_binprm_set_flags(bprm, BPF_BINPRM_LOADER);
out:
	bpf_map_delete_elem(&per_thread, &walk.key);
	return err;
}

SEC(".struct_ops.link")
struct binfmt_misc_ops tohru_origin = {
	.match = (void *)origin_match,
	.load = (void *)origin_load,
	.name = "tohru_origin",
};

char LICENSE[] SEC("license") = "Dual MIT/GPL";
