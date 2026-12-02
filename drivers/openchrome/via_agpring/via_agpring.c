// SPDX-License-Identifier: GPL-2.0
/*
 * via_agpring: a command ring for the VIA CX700's command regulator, in AGP
 * memory, for X drivers that run without DRM.
 *
 * The regulator fetches commands as an AGP bus master. Without DRM (and with
 * no /dev/agpgart, which needs CONFIG_DRM_LEGACY) nobody enables AGP or binds
 * pages into the aperture, so there is no address it can fetch from safely.
 * This module enables AGP, allocates and binds `pages` pages at the start of
 * the aperture, and offers them through /dev/via_agpring: read() gives
 * "bus=0x... size=0x...", mmap() maps the pages (uncached/write-combined).
 */
#include <linux/module.h>
#include <linux/agp_backend.h>
#include <linux/miscdevice.h>
#include <linux/fs.h>
#include <linux/mm.h>
#include <linux/uaccess.h>

static int pages = 64;
module_param(pages, int, 0444);
MODULE_PARM_DESC(pages, "Ring size in pages (default 64 = 256 KiB)");

static struct agp_bridge_data *bridge;
static struct agp_memory *mem;
static struct agp_kern_info info;
static unsigned long bus;

static ssize_t ring_read(struct file *f, char __user *buf, size_t len, loff_t *off)
{
	char s[96];
	int n = scnprintf(s, sizeof(s), "bus=0x%08lx size=0x%x mode=0x%08lx\n", bus,
			  pages * (int)PAGE_SIZE, (unsigned long)info.mode);

	return simple_read_from_buffer(buf, len, off, s, n);
}

static int ring_mmap(struct file *f, struct vm_area_struct *vma)
{
	unsigned long size = vma->vm_end - vma->vm_start, i;
	int ret;

	if (vma->vm_pgoff || size > (unsigned long)pages * PAGE_SIZE)
		return -EINVAL;
	vma->vm_page_prot = pgprot_writecombine(vma->vm_page_prot);
	for (i = 0; i < size >> PAGE_SHIFT; i++) {
		ret = remap_pfn_range(vma, vma->vm_start + i * PAGE_SIZE, page_to_pfn(mem->pages[i]),
				      PAGE_SIZE, vma->vm_page_prot);
		if (ret)
			return ret;
	}
	return 0;
}

static const struct file_operations ring_fops = {
	.owner = THIS_MODULE,
	.read = ring_read,
	.mmap = ring_mmap,
	.llseek = default_llseek,
};

static struct miscdevice ring_dev = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "via_agpring",
	.fops = &ring_fops,
	.mode = 0600,
};

static int __init ring_init(void)
{
	int ret;

	bridge = agp_backend_acquire(NULL);
	if (!bridge)
		return -ENODEV;
	ret = agp_copy_info(bridge, &info);
	if (ret)
		goto release;
	mem = agp_allocate_memory(bridge, pages, AGP_NORMAL_MEMORY);
	if (!mem) {
		ret = -ENOMEM;
		goto release;
	}
	ret = agp_bind_memory(mem, 0);
	if (ret)
		goto free;
	agp_enable(bridge, info.mode);
	bus = info.aper_base;
	ret = misc_register(&ring_dev);
	if (ret)
		goto unbind;
	pr_info("via_agpring: %d pages at aperture bus 0x%08lx (aperture %zu MiB), AGP mode 0x%08lx\n",
		pages, bus, info.aper_size, (unsigned long)info.mode);
	return 0;
unbind:
	agp_unbind_memory(mem);
free:
	agp_free_memory(mem);
release:
	agp_backend_release(bridge);
	return ret;
}

static void __exit ring_exit(void)
{
	misc_deregister(&ring_dev);
	agp_unbind_memory(mem);
	agp_free_memory(mem);
	agp_backend_release(bridge);
}

module_init(ring_init);
module_exit(ring_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("AGP command ring for VIA UniChrome without DRM");
