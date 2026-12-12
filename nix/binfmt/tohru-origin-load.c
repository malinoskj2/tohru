// SPDX-License-Identifier: MIT
// Usage: tohru-origin-load OBJECT PIN
// Loads the tohru_origin binfmt_misc handler from OBJECT and pins its struct_ops
// link at PIN (on bpffs), so it outlives this process until the pin is removed.
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <bpf/libbpf.h>

int main(int argc, char **argv)
{
	struct bpf_object *object;
	struct bpf_map *ops;
	struct bpf_link *link;
	int err;

	if (argc != 3) {
		fprintf(stderr, "usage: %s OBJECT PIN\n", argv[0]);
		return 2;
	}
	if (access(argv[2], F_OK) == 0) {
		fprintf(stderr, "%s already exists; remove it to load again\n", argv[2]);
		return 1;
	}
	object = bpf_object__open_file(argv[1], NULL);
	if (!object) {
		fprintf(stderr, "cannot open %s: %s\n", argv[1], strerror(errno));
		return 1;
	}
	err = bpf_object__load(object);
	if (err) {
		fprintf(stderr, "the kernel refused the handler (%s); it needs Linux 7.3+ with CONFIG_BINFMT_MISC_BPF\n",
			strerror(-err));
		return 1;
	}
	ops = bpf_object__find_map_by_name(object, "tohru_origin");
	if (!ops) {
		fprintf(stderr, "%s has no tohru_origin struct_ops map\n", argv[1]);
		return 1;
	}
	link = bpf_map__attach_struct_ops(ops);
	if (!link) {
		fprintf(stderr, "cannot register the handler: %s\n", strerror(errno));
		return 1;
	}
	err = bpf_link__pin(link, argv[2]);
	if (err) {
		fprintf(stderr, "cannot pin the handler at %s: %s\n", argv[2], strerror(-err));
		return 1;
	}
	return 0;
}
