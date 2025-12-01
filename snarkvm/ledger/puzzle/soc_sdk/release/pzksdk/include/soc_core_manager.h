#ifndef SOC_CORE_MANAGER_H
#define SOC_CORE_MANAGER_H
#include "device.h"
#ifdef __cplusplus
extern "C"
{
#endif
    namespace pzk
    {
        class accsoc_t;
        class CoreManage;
    }

    struct acc_soc_core
    {
        /* core manage */
        pzk::CoreManage *core_manage;
    };
    extern struct acc_soc_core *core;
    pzk::accsoc_t *get_accsoc(bool enable_id, uint32_t id);
    void init_core();
    void pipezk_write_data(pzk::accsoc_t *engine, const uint64_t dev_addr, const unsigned char *data, uint64_t size);
    void pipezk_read_data(pzk::accsoc_t *engine, const uint64_t dev_addr, unsigned char *data, uint64_t size);
    unsigned int pipezk_ntt_kernel(pzk::accsoc_t *engine, NTT_Mode mode, uint64_t in_dev_addr, uint64_t tmp_dev_addr, uint64_t out_dev_addr, uint8_t log_size_of_group, bool wait_done);
    unsigned int pipezk_msm_kernel(pzk::accsoc_t *engine, uint64_t points_dev_addr, uint64_t scalar_dev_addr, uint64_t out_dev_addr, uint8_t log_size_of_group, uint8_t point_bytes, bool last);
    unsigned int pipezk_soc_mul_mod(pzk::accsoc_t *engine, uint64_t a_dev_addr, uint64_t b_dev_addr, uint64_t c_dev_addr, uint64_t out_dev_addr, uint8_t log_size_of_group, Operate mode, bool wait_done);
    int block_alloc_ddr(pzk::accsoc_t *engine, uint64_t &addr, uint64_t size);
    int block_alloc_ddr_id(pzk::accsoc_t *engine, uint64_t &addr, uint64_t size, uint8_t ddr_index);
    int block_alloc_ddr_8g(pzk::accsoc_t *engine, uint64_t &addr0, uint64_t &addr1);
    int block_alloc_pair(pzk::accsoc_t *engine, uint64_t &addr0, uint64_t size0, uint64_t &addr1, uint64_t size1);
    int block_alloc_ddr_three(pzk::accsoc_t *engine, uint64_t &addr0, uint64_t size0, uint64_t &addr1, uint64_t size1, uint64_t &addr2, uint64_t size2);
    void block_free_ddr(pzk::accsoc_t *engine, uint64_t addr);
    void block_set_msm_mutex(pzk::accsoc_t *engine);
    void remove_msm_mutex(pzk::accsoc_t *engine);
    void reset_ddr(pzk::accsoc_t *engine);
    bool get_msm_mutex(pzk::accsoc_t *engine);
    int alloc_ddr_core(pzk::accsoc_t *engine, uint64_t &addr, uint64_t size);
    int alloc_ddr_id_core(pzk::accsoc_t *engine, uint64_t &addr, uint64_t size, uint8_t ddr_index);
    int alloc_ddr_8g_core(pzk::accsoc_t *engine, uint64_t &addr0, uint64_t &addr1);
    int alloc_ddr_pair_core(pzk::accsoc_t *engine, uint64_t &addr0, uint64_t size0, uint64_t &addr1, uint64_t size1);
    int alloc_ddr_three_core(pzk::accsoc_t *engine, uint64_t &addr0, uint64_t size0, uint64_t &addr1, uint64_t size1, uint64_t &addr2, uint64_t size2);
    int try_set_msm_state(pzk::accsoc_t *engine);
    void set_msm_state(pzk::accsoc_t *engine, uint8_t hold_op);
#ifdef __cplusplus
}
#endif
#endif