#define _GNU_SOURCE
#include <stdio.h>
#include <unistd.h>
#include <fcntl.h>
#include <string.h>
#include <stdlib.h>
#include <errno.h>
#include <time.h>
#include <poll.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <net/if.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <arpa/inet.h>
static void mod(const char*n){char p[64];snprintf(p,64,"/m/%s.ko",n);int f=open(p,O_RDONLY);if(f<0||syscall(SYS_finit_module,f,"",0))printf("MODFAIL %s %d\n",n,errno);close(f);}
static double now(){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return t.tv_sec+t.tv_nsec/1e9;}
static void ifup(const char*n,const char*ip){int s=socket(AF_INET,SOCK_DGRAM,0);struct ifreq r={0};strcpy(r.ifr_name,n);struct sockaddr_in*a=(void*)&r.ifr_addr;a->sin_family=AF_INET;inet_pton(AF_INET,ip,&a->sin_addr);if(ioctl(s,SIOCSIFADDR,&r))printf("IP %d\n",errno);inet_pton(AF_INET,"255.255.255.0",&a->sin_addr);ioctl(s,SIOCSIFNETMASK,&r);r.ifr_flags=IFF_UP|IFF_RUNNING;ioctl(s,SIOCSIFFLAGS,&r);close(s);}
int main(){setbuf(stdout,0);mkdir("/proc",0755);mount("proc","/proc","proc",0,0);mkdir("/dev",0755);mount("dev","/dev","devtmpfs",0,0);
 char id[64]={0},cl[512]={0};FILE*f=fopen("/proc/sys/kernel/random/boot_id","r");fgets(id,9,f);fclose(f);f=fopen("/proc/cmdline","r");fgets(cl,512,f);fclose(f);
 mod("virtio_blk");mod("failover");mod("net_failover");mod("virtio_net");usleep(300000);
 int client=!!strstr(cl,"role=client");ifup("eth0",client?"10.9.0.2":"10.9.0.1");
 if(client){ /* 한 TCP 연결로 0.1초마다 번호를 주고받는다 */
  struct sockaddr_in a={.sin_family=AF_INET,.sin_port=htons(7)};inet_pton(AF_INET,"10.9.0.1",&a.sin_addr);
  for(;;){int s=socket(AF_INET,SOCK_STREAM,0),one=1;if(connect(s,(void*)&a,sizeof a)){printf("NOCONN %d\n",errno);close(s);sleep(1);continue;}
   setsockopt(s,6,TCP_NODELAY,&one,4);printf("CONNECTED\n");unsigned long i=0;double mx=0,sum=0;
   for(;;){char b[128],w[128];i++;snprintf(w,128,"%lu",i);double t=now();if(write(s,w,strlen(w)+1)<0){printf("LOST write %d at %lu\n",errno,i);break;}
    int n=read(s,b,128);if(n<=0){printf("LOST read %d at %lu\n",errno,i);break;}double d=now()-t;if(strtoul(b,0,10)!=i)printf("BADSEQ want %lu got %s\n",i,b);
    sum+=d;if(d>mx)mx=d;if(d>.8)printf("GAP seq %lu %.2fs\n",i,d);if(i%10==0){printf("CLI %s avg %.0fms max %.2fs\n",b,sum/10*1e3,mx);sum=0;mx=0;}usleep(100000);}
   close(s);}}
 if(!fork()){int s=socket(AF_INET,SOCK_STREAM,0),one=1;struct sockaddr_in a={.sin_family=AF_INET,.sin_port=htons(7)};setsockopt(s,1,SO_REUSEADDR,&one,4);bind(s,(void*)&a,sizeof a);listen(s,4);
  for(;;){int c=accept(s,0,0);setsockopt(c,6,TCP_NODELAY,&one,4);char b[128],o[160];int n;while((n=read(c,b,127))>0){b[n]=0;snprintf(o,160,"%s %s",b,id);if(write(c,o,strlen(o)+1)<0)break;}close(c);}}
 int d=open("/dev/vda",O_RDWR|O_DIRECT|O_SYNC);if(d<0)printf("NODISK %d\n",errno);char*w,*r;posix_memalign((void**)&w,4096,4096);posix_memalign((void**)&r,4096,4096);
 size_t n=16<<20;char*m=malloc(n);unsigned long i=0;
 for(;;){i++;for(size_t k=0;k<n;k+=4096)m[k]=i;memset(w,0,4096);snprintf(w,64,"%s %lu",id,i);if(pwrite(d,w,4096,i%4096*4096)!=4096)printf("WERR %lu %d\n",i,errno);
  for(int q=1;q<=20&&q<i;q++){char e[64];snprintf(e,64,"%s %lu",id,i-q);if(pread(d,r,4096,(i-q)%4096*4096)!=4096||strcmp(e,r)){printf("BADDISK want %s got %.40s\n",e,r);break;}}
  printf("CNT %s %lu\n",id,i);usleep(200000);}}
